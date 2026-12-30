use crate::provision::resolve_esp32_addr_with_cache;
use serde::Deserialize;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const POLL_INTERVAL_MS: u64 = 500;
const MAX_POLLS: u32 = 480;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ControllerOtaStage {
    Idle,
    Checking,
    UpdateAvailable,
    NoUpdateAvailable,
    Downloading,
    Flashing,
    Done,
    Error,
}

impl ControllerOtaStage {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Idle => "idle",
            Self::Checking => "checking",
            Self::UpdateAvailable => "update_available",
            Self::NoUpdateAvailable => "up_to_date",
            Self::Downloading => "downloading",
            Self::Flashing => "flashing",
            Self::Done => "done",
            Self::Error => "error",
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
struct ControllerOtaInfoJson {
    #[serde(default)]
    update_available: Option<bool>,
    #[serde(default)]
    has_update: Option<bool>,
    #[serde(default)]
    available: Option<bool>,
    #[serde(default)]
    latest_version: String,
    #[serde(default)]
    current_version: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    notes: String,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Clone, Deserialize)]
struct ControllerOtaStatusJson {
    #[serde(default)]
    state: String,
    #[serde(default)]
    progress: f32,
    #[serde(default)]
    dl_progress: Option<f32>,
    #[serde(default)]
    flash_progress: Option<f32>,
    #[serde(default)]
    running: bool,
    #[serde(default)]
    done: bool,
    #[serde(default)]
    elapsed_sec: u64,
    #[serde(default)]
    message: String,
}

#[derive(Debug, Clone)]
enum ControllerOtaEvent {
    CheckCompleted {
        available: bool,
        summary: String,
        message: String,
    },
    Progress {
        stage: ControllerOtaStage,
        progress: f32,
        dl_progress: f32,
        flash_progress: f32,
        elapsed_secs: u64,
        message: String,
    },
    Finished {
        ok: bool,
        message: String,
    },
}

pub struct ControllerOtaManager {
    pub stage: ControllerOtaStage,
    pub update_available: bool,
    pub available_summary: String,
    pub updating: bool,
    pub progress: f32,
    pub dl_progress: f32,
    pub flash_progress: f32,
    pub elapsed_secs: u64,
    pub message: String,
    events: Arc<Mutex<Vec<ControllerOtaEvent>>>,
}

impl Default for ControllerOtaManager {
    fn default() -> Self {
        Self::new()
    }
}

impl ControllerOtaManager {
    pub fn new() -> Self {
        Self {
            stage: ControllerOtaStage::Idle,
            update_available: false,
            available_summary: String::new(),
            updating: false,
            progress: 0.0,
            dl_progress: 0.0,
            flash_progress: 0.0,
            elapsed_secs: 0,
            message: "Ready to check controller firmware updates.".to_string(),
            events: Arc::new(Mutex::new(Vec::new())),
        }
    }

    pub fn stage_label(&self) -> &'static str {
        self.stage.as_str()
    }

    pub fn check_updates(&mut self, cached_ip: Option<String>) {
        if self.updating || self.stage == ControllerOtaStage::Checking {
            return;
        }
        self.stage = ControllerOtaStage::Checking;
        self.update_available = false;
        self.available_summary = "Checking controller firmware...".to_string();
        self.message = format!(
            "Checking controller firmware updates ({})...",
            self.stage_label()
        );

        let events_arc = self.events.clone();
        thread::spawn(move || {
            run_controller_check_worker(cached_ip, events_arc);
        });
    }

    pub fn start_update<F>(&mut self, cached_ip: Option<String>, on_prepare_stop: F)
    where
        F: FnOnce(),
    {
        if self.updating {
            return;
        }
        on_prepare_stop();

        self.updating = true;
        self.stage = ControllerOtaStage::Downloading;
        self.progress = 0.04;
        self.dl_progress = 0.05;
        self.flash_progress = 0.0;
        self.elapsed_secs = 0;
        self.message = format!(
            "Starting controller firmware download & flash ({})...",
            self.stage_label()
        );

        let events_arc = self.events.clone();
        thread::spawn(move || {
            run_controller_ota_worker(cached_ip, events_arc);
        });
    }

    pub fn poll<F>(&mut self, mut on_status: F)
    where
        F: FnMut(String),
    {
        let drained: Vec<ControllerOtaEvent> = if let Ok(mut guard) = self.events.lock() {
            guard.drain(..).collect()
        } else {
            Vec::new()
        };

        for ev in drained {
            match ev {
                ControllerOtaEvent::CheckCompleted {
                    available,
                    summary,
                    message,
                } => {
                    self.update_available = available;
                    self.available_summary = summary;
                    self.stage = if available {
                        ControllerOtaStage::UpdateAvailable
                    } else {
                        ControllerOtaStage::NoUpdateAvailable
                    };
                    if !message.is_empty() {
                        self.message = message.clone();
                        on_status(message);
                    }
                }
                ControllerOtaEvent::Progress {
                    stage,
                    progress,
                    dl_progress,
                    flash_progress,
                    elapsed_secs,
                    message,
                } => {
                    self.updating = true;
                    self.stage = stage;
                    self.progress = progress.clamp(0.0, 1.0);
                    self.dl_progress = dl_progress.clamp(0.0, 1.0);
                    self.flash_progress = flash_progress.clamp(0.0, 1.0);
                    self.elapsed_secs = elapsed_secs;
                    if !message.is_empty() {
                        self.message = message.clone();
                        on_status(message);
                    }
                }
                ControllerOtaEvent::Finished { ok, message } => {
                    self.updating = false;
                    if ok {
                        self.stage = ControllerOtaStage::Done;
                        self.update_available = false;
                        self.progress = 1.0;
                        self.dl_progress = 1.0;
                        self.flash_progress = 1.0;
                    } else {
                        self.stage = ControllerOtaStage::Error;
                    }
                    if !message.is_empty() {
                        self.message = message.clone();
                        on_status(message);
                    }
                }
            }
        }
    }
}

fn push_event(events: &Arc<Mutex<Vec<ControllerOtaEvent>>>, ev: ControllerOtaEvent) {
    if let Ok(mut guard) = events.lock() {
        guard.push(ev);
    }
}

fn run_controller_check_worker(
    cached_ip: Option<String>,
    events: Arc<Mutex<Vec<ControllerOtaEvent>>>,
) {
    let Some(addr) = resolve_esp32_addr_with_cache(cached_ip.as_deref()) else {
        push_event(
            &events,
            ControllerOtaEvent::CheckCompleted {
                available: false,
                summary: "Controller unreachable".to_string(),
                message: "Controller IP not found on network.".to_string(),
            },
        );
        return;
    };

    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            push_event(
                &events,
                ControllerOtaEvent::CheckCompleted {
                    available: false,
                    summary: "Check failed".to_string(),
                    message: format!("HTTP client error: {}", e),
                },
            );
            return;
        }
    };

    let base_url = format!("http://{}", addr.ip());
    let check_url = format!("{}/ota-check", base_url);

    match client.get(&check_url).send() {
        Ok(resp) if resp.status().is_success() => {
            if let Ok(info) = resp.json::<ControllerOtaInfoJson>() {
                let avail = info
                    .update_available
                    .or(info.has_update)
                    .or(info.available)
                    .unwrap_or(!info.latest_version.trim().is_empty());

                let ver_label = if !info.latest_version.trim().is_empty() {
                    if !info.current_version.trim().is_empty() {
                        format!(
                            "v{} -> v{}",
                            info.current_version.trim(),
                            info.latest_version.trim()
                        )
                    } else {
                        format!("v{}", info.latest_version.trim())
                    }
                } else if !info.version.trim().is_empty() {
                    format!("v{}", info.version.trim())
                } else if avail {
                    "New firmware ready".to_string()
                } else {
                    "Up to date".to_string()
                };

                let detail = if !info.notes.trim().is_empty() {
                    info.notes.trim().to_string()
                } else if !info.message.trim().is_empty() {
                    info.message.trim().to_string()
                } else if avail {
                    format!(
                        "Controller update available ({}). Click Download/Update to install.",
                        ver_label
                    )
                } else {
                    "No updates available.".to_string()
                };

                push_event(
                    &events,
                    ControllerOtaEvent::CheckCompleted {
                        available: avail,
                        summary: ver_label,
                        message: detail,
                    },
                );
                return;
            }
        }
        _ => {}
    }

    let status_url = format!("{}/ota-status", base_url);
    match client.get(&status_url).send() {
        Ok(resp) if resp.status().is_success() => {
            push_event(
                &events,
                ControllerOtaEvent::CheckCompleted {
                    available: true,
                    summary: "OTA Ready".to_string(),
                    message: "Controller OTA endpoint reachable. Ready to update.".to_string(),
                },
            );
        }
        Ok(resp) => {
            push_event(
                &events,
                ControllerOtaEvent::CheckCompleted {
                    available: false,
                    summary: format!("HTTP {}", resp.status().as_u16()),
                    message: "No updates available.".to_string(),
                },
            );
        }
        Err(_) => {
            push_event(
                &events,
                ControllerOtaEvent::CheckCompleted {
                    available: false,
                    summary: "Offline".to_string(),
                    message: "No updates available (controller offline).".to_string(),
                },
            );
        }
    }
}

fn run_controller_ota_worker(
    cached_ip: Option<String>,
    events: Arc<Mutex<Vec<ControllerOtaEvent>>>,
) {
    let Some(addr) = resolve_esp32_addr_with_cache(cached_ip.as_deref()) else {
        push_event(
            &events,
            ControllerOtaEvent::Finished {
                ok: false,
                message: "Controller IP not found on network.".to_string(),
            },
        );
        return;
    };

    let base_url = format!("http://{}", addr.ip());
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(6))
        .build()
    {
        Ok(c) => c,
        Err(e) => {
            push_event(
                &events,
                ControllerOtaEvent::Finished {
                    ok: false,
                    message: format!("HTTP client error: {}", e),
                },
            );
            return;
        }
    };

    let pull_url = format!("{}/ota-pull", base_url);
    match client.post(&pull_url).send() {
        Ok(resp) if resp.status().is_success() || resp.status().as_u16() == 202 => {}
        Ok(resp) => {
            push_event(
                &events,
                ControllerOtaEvent::Finished {
                    ok: false,
                    message: format!("Controller OTA rejected (HTTP {}).", resp.status().as_u16()),
                },
            );
            return;
        }
        Err(e) => {
            push_event(
                &events,
                ControllerOtaEvent::Finished {
                    ok: false,
                    message: format!("Failed to trigger Controller OTA: {}", e),
                },
            );
            return;
        }
    }

    let status_url = format!("{}/ota-status", base_url);
    let mut consecutive_poll_errors = 0u8;
    let mut saw_running = false;
    let mut saw_flashing = false;
    let mut max_polls = MAX_POLLS;

    while max_polls > 0 {
        max_polls -= 1;
        thread::sleep(Duration::from_millis(POLL_INTERVAL_MS));

        match client.get(&status_url).send() {
            Ok(resp) if resp.status().is_success() => {
                consecutive_poll_errors = 0;
                if let Ok(st) = resp.json::<ControllerOtaStatusJson>() {
                    if st.running {
                        saw_running = true;
                    }
                    if st.state == "flashing" {
                        saw_flashing = true;
                    }

                    let clamped_p = st.progress.clamp(0.0, 1.0);
                    let (stage, dl_p, fl_p) = match st.state.as_str() {
                        "checking" => (ControllerOtaStage::Checking, 0.1, 0.0),
                        "downloading" => {
                            let dl = st
                                .dl_progress
                                .unwrap_or((clamped_p * 2.0).clamp(0.1, 1.0))
                                .clamp(0.0, 1.0);
                            (ControllerOtaStage::Downloading, dl, 0.0)
                        }
                        "flashing" => {
                            let fl = st
                                .flash_progress
                                .unwrap_or(((clamped_p - 0.15) / 0.84).clamp(0.0, 1.0))
                                .clamp(0.0, 1.0);
                            (ControllerOtaStage::Flashing, 1.0, fl)
                        }
                        "done" => (ControllerOtaStage::Done, 1.0, 1.0),
                        "error" => (ControllerOtaStage::Error, clamped_p, clamped_p),
                        _ => {
                            let stage = if saw_flashing {
                                ControllerOtaStage::Flashing
                            } else {
                                ControllerOtaStage::Downloading
                            };
                            (stage, clamped_p, clamped_p)
                        }
                    };

                    push_event(
                        &events,
                        ControllerOtaEvent::Progress {
                            stage,
                            progress: clamped_p,
                            dl_progress: dl_p,
                            flash_progress: fl_p,
                            elapsed_secs: st.elapsed_sec,
                            message: st.message.clone(),
                        },
                    );

                    if st.done || st.state == "done" || st.state == "error" {
                        let is_ok = st.state != "error";
                        let final_msg = if st.message.is_empty() {
                            if is_ok {
                                "Controller firmware update completed.".to_string()
                            } else {
                                "Controller firmware update failed.".to_string()
                            }
                        } else {
                            st.message
                        };
                        push_event(
                            &events,
                            ControllerOtaEvent::Finished {
                                ok: is_ok,
                                message: final_msg,
                            },
                        );
                        return;
                    }
                }
            }
            Ok(_) | Err(_) => {
                consecutive_poll_errors += 1;
                if saw_running && saw_flashing && consecutive_poll_errors >= 2 {
                    push_event(
                        &events,
                        ControllerOtaEvent::Finished {
                            ok: true,
                            message: "Controller flashed and rebooting.".to_string(),
                        },
                    );
                    return;
                }
                if consecutive_poll_errors >= 14 {
                    push_event(
                        &events,
                        ControllerOtaEvent::Finished {
                            ok: false,
                            message: "Lost connection to controller during OTA.".to_string(),
                        },
                    );
                    return;
                }
            }
        }
    }

    push_event(
        &events,
        ControllerOtaEvent::Finished {
            ok: false,
            message: "Controller OTA timed out.".to_string(),
        },
    );
}
