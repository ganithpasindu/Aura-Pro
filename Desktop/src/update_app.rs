use crate::config::{load_layout_config, save_layout_config, LayoutConfig};
use futures_util::StreamExt;
use semver::Version;
use serde::Deserialize;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{exit, Command};
use std::sync::mpsc::{self, Receiver, Sender};
use tokio::fs::File;
use tokio::io::AsyncWriteExt;

pub const GITHUB_OWNER: &str = "ganithpasindu";
pub const GITHUB_REPO: &str = "Aura-Pro";
pub const SETUP_ASSET_NAME: &str = "Aura_pro_Setup.exe";

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    body: String,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppUpdateStepState {
    Idle,
    Checking,
    UpdateAvailable {
        latest_version: String,
        download_url: String,
        release_notes: String,
    },
    UpToDate,
    Downloading,
    Downloaded {
        installer_path: PathBuf,
        version: String,
    },
    Error(String),
}

#[derive(Debug, Clone)]
pub enum AppUpdateEvent {
    Status(String),
    CheckResult {
        available: bool,
        latest_version: String,
        download_url: String,
        release_notes: String,
        status_text: String,
    },
    Progress(f32),
    Downloaded(PathBuf),
    Error(String),
}

pub struct WhatsNewStartupInfo {
    pub show_whats_new: bool,
    pub old_version: String,
    pub new_version: String,
    pub release_notes: String,
}

pub struct AppUpdateController {
    tx: Sender<AppUpdateEvent>,
    rx: Receiver<AppUpdateEvent>,
    pub step: AppUpdateStepState,
    pub checking: bool,
    pub checked_once: bool,
    pub update_available: bool,
    pub available_version_str: String,
    pub status_message: String,
    pub updating: bool,
    pub downloaded_ready: bool,
    pub progress: f32,
    pending_download_url: Option<String>,
    pending_release_notes: String,
    downloaded_installer_path: Option<PathBuf>,
}

impl Default for AppUpdateController {
    fn default() -> Self {
        Self::new()
    }
}

impl AppUpdateController {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::channel();
        Self {
            tx,
            rx,
            step: AppUpdateStepState::Idle,
            checking: false,
            checked_once: false,
            update_available: false,
            available_version_str: String::new(),
            status_message: String::new(),
            updating: false,
            downloaded_ready: false,
            progress: 0.0,
            pending_download_url: None,
            pending_release_notes: String::new(),
            downloaded_installer_path: None,
        }
    }

    pub fn check_for_update(&mut self, rt: &tokio::runtime::Runtime) {
        if self.checking || self.updating {
            return;
        }
        self.checking = true;
        self.step = AppUpdateStepState::Checking;
        self.update_available = false;
        self.available_version_str.clear();
        self.downloaded_ready = false;
        self.downloaded_installer_path = None;
        self.progress = 0.0;
        self.status_message = "Checking for updates...".to_string();

        let tx = self.tx.clone();
        rt.spawn(async move {
            run_check_update_flow(tx).await;
        });
    }

    pub fn start_download(&mut self, rt: &tokio::runtime::Runtime) {
        if self.updating || self.checking || !self.update_available {
            return;
        }
        let Some(url) = self.pending_download_url.clone() else {
            return;
        };

        self.updating = true;
        self.downloaded_ready = false;
        self.progress = 0.0;
        self.status_message = "Downloading installer...".to_string();
        self.step = AppUpdateStepState::Downloading;

        let tx = self.tx.clone();
        rt.spawn(async move {
            run_download_update_flow(tx, url).await;
        });
    }

    pub fn install_downloaded<F>(&mut self, mut on_status: F, on_before_install: impl FnMut())
    where
        F: FnMut(String),
    {
        let Some(path) = self.downloaded_installer_path.clone() else {
            let msg = "No downloaded installer ready yet.".to_string();
            self.status_message = msg.clone();
            on_status(msg);
            return;
        };
        if !path.exists() {
            self.downloaded_ready = false;
            let msg = "Downloaded installer file not found. Please download again.".to_string();
            self.status_message = msg.clone();
            on_status(msg);
            return;
        }

        save_pending_release_notes(&self.pending_release_notes);
        let mut before_cb = on_before_install;
        before_cb();
        if let Err(e) = launch_installer_and_exit(&path) {
            self.status_message = e.clone();
            on_status(e);
        }
    }

    pub fn poll<F>(&mut self, mut on_status: F, on_before_install: impl FnMut())
    where
        F: FnMut(String),
    {
        let mut before_cb = Some(on_before_install);
        while let Ok(ev) = self.rx.try_recv() {
            match ev {
                AppUpdateEvent::Status(s) => {
                    self.status_message = s.clone();
                    on_status(s);
                }
                AppUpdateEvent::CheckResult {
                    available,
                    latest_version,
                    download_url,
                    release_notes,
                    status_text,
                } => {
                    self.checking = false;
                    self.checked_once = true;
                    self.update_available = available;
                    self.status_message = status_text.clone();
                    if available {
                        self.available_version_str = format!("v{}", latest_version);
                        self.pending_download_url = Some(download_url.clone());
                        self.pending_release_notes = release_notes.clone();
                        self.step = AppUpdateStepState::UpdateAvailable {
                            latest_version,
                            download_url,
                            release_notes,
                        };
                    } else {
                        self.available_version_str.clear();
                        self.pending_download_url = None;
                        self.step = AppUpdateStepState::UpToDate;
                    }
                    on_status(status_text);
                }
                AppUpdateEvent::Progress(p) => {
                    self.progress = p.clamp(0.0, 1.0);
                }
                AppUpdateEvent::Downloaded(path) => {
                    self.progress = 1.0;
                    self.updating = false;
                    self.downloaded_ready = true;
                    self.downloaded_installer_path = Some(path.clone());
                    self.step = AppUpdateStepState::Downloaded {
                        installer_path: path,
                        version: self.available_version_str.clone(),
                    };
                    if let Some(mut cb) = before_cb.take() {
                        cb();
                    }
                    let msg = "Update downloaded. Click Install to apply.".to_string();
                    self.status_message = msg.clone();
                    on_status(msg);
                }
                AppUpdateEvent::Error(e) => {
                    self.checking = false;
                    self.checked_once = true;
                    self.updating = false;
                    self.status_message = e.clone();
                    self.step = AppUpdateStepState::Error(e.clone());
                    on_status(e);
                }
            }
        }
    }
}

pub fn prepare_whats_new_on_startup(layout: &mut LayoutConfig) -> WhatsNewStartupInfo {
    sync_windows_startup_path_if_enabled();

    let has_existing_setup =
        layout.setup_completed || (layout.total_leds() > 0 && layout.last_esp_ip.is_some());

    if has_existing_setup && !layout.setup_completed {
        layout.setup_completed = true;
    }

    let current_ver = env!("CARGO_PKG_VERSION").to_string();
    let mut show_whats_new = false;
    let mut old_ver_display = String::new();
    let mut notes_display = layout.pending_release_notes.clone().unwrap_or_default();
    let mut should_save = false;

    match layout.last_seen_version.clone() {
        Some(prev_ver) if prev_ver != current_ver => {
            show_whats_new = true;
            old_ver_display = prev_ver;
        }
        Some(_) => {}
        None => {
            if has_existing_setup {
                show_whats_new = true;
                old_ver_display = "previous".to_string();
            } else {
                layout.last_seen_version = Some(current_ver.clone());
                should_save = true;
            }
        }
    }

    if notes_display.is_empty() && show_whats_new {
        notes_display = format!(
            "• Updated from v{} to v{}.\n• Controller UI refinements and bug fixes applied.",
            old_ver_display, current_ver
        );
    }

    if should_save {
        let _ = save_layout_config(layout);
    }

    WhatsNewStartupInfo {
        show_whats_new,
        old_version: old_ver_display,
        new_version: current_ver,
        release_notes: notes_display,
    }
}

pub fn mark_whats_new_seen(layout: &mut LayoutConfig) {
    layout.last_seen_version = Some(env!("CARGO_PKG_VERSION").to_string());
    layout.pending_release_notes = None;
    let _ = save_layout_config(layout);
}

fn save_pending_release_notes(notes: &str) {
    let trimmed = notes.trim();
    if trimmed.is_empty() {
        return;
    }
    let mut cfg = load_layout_config().unwrap_or_else(|_| LayoutConfig::default());
    cfg.pending_release_notes = Some(trimmed.to_string());
    let _ = save_layout_config(&cfg);
}

fn parse_version_lenient(raw: &str) -> Result<Version, semver::Error> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    Version::parse(cleaned)
}

pub fn launch_installer_and_exit(installer_path: &Path) -> Result<(), String> {
    let mut cmd = Command::new(installer_path);
    cmd.args([
        "/VERYSILENT",
        "/SUPPRESSMSGBOXES",
        "/NORESTART",
        "/CLOSEAPPLICATIONS",
    ]);

    #[cfg(windows)]
    {
        const CREATE_NO_WINDOW: u32 = 0x08000000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|e| format!("Failed to start silent installer: {}", e))?;
    exit(0);
}

fn is_matching_setup_asset(asset_name: &str) -> bool {
    let lower_name = asset_name.trim().to_ascii_lowercase();
    if !lower_name.ends_with(".exe") {
        return false;
    }
    let stem = &lower_name[..lower_name.len() - 4];
    let base_stem = SETUP_ASSET_NAME
        .trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_string();

    stem == base_stem
        || stem.starts_with(&format!("{}_", base_stem))
        || stem.starts_with(&format!("{}-", base_stem))
        || stem.starts_with(&format!("{} ", base_stem))
}

async fn fetch_latest_release() -> Result<GithubRelease, Box<dyn std::error::Error + Send + Sync>> {
    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(30))
        .build()?;

    let api_url = format!(
        "https://api.github.com/repos/{}/{}/releases/latest",
        GITHUB_OWNER, GITHUB_REPO
    );

    let release: GithubRelease = client
        .get(&api_url)
        .header(
            "User-Agent",
            format!("{}/{}", GITHUB_REPO, env!("CARGO_PKG_VERSION")),
        )
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;

    Ok(release)
}

pub async fn run_check_update_flow(tx: Sender<AppUpdateEvent>) {
    match inner_check_update().await {
        Ok(ev) => {
            let _ = tx.send(ev);
        }
        Err(err) => {
            let _ = tx.send(AppUpdateEvent::Error(format!("Update check failed: {}", err)));
        }
    }
}

async fn inner_check_update() -> Result<AppUpdateEvent, Box<dyn std::error::Error + Send + Sync>> {
    let release = fetch_latest_release().await?;
    let latest_ver = parse_version_lenient(&release.tag_name)?;
    let current_ver = parse_version_lenient(env!("CARGO_PKG_VERSION"))?;

    if latest_ver <= current_ver {
        return Ok(AppUpdateEvent::CheckResult {
            available: false,
            latest_version: latest_ver.to_string(),
            download_url: String::new(),
            release_notes: String::new(),
            status_text: "No updates available.".to_string(),
        });
    }

    let asset = release
        .assets
        .into_iter()
        .find(|a| is_matching_setup_asset(&a.name))
        .ok_or_else(|| {
            format!(
                "Asset starting with '{}' not found in release {}",
                SETUP_ASSET_NAME.trim_end_matches(".exe"),
                release.tag_name
            )
        })?;

    Ok(AppUpdateEvent::CheckResult {
        available: true,
        latest_version: latest_ver.to_string(),
        download_url: asset.browser_download_url,
        release_notes: release.body,
        status_text: format!("Update v{} available. Click Download.", latest_ver),
    })
}

pub async fn run_download_update_flow(tx: Sender<AppUpdateEvent>, download_url: String) {
    if let Err(err) = inner_download_update(&tx, &download_url).await {
        let _ = tx.send(AppUpdateEvent::Error(format!(
            "App download failed: {}",
            err
        )));
    }
}

async fn inner_download_update(
    tx: &Sender<AppUpdateEvent>,
    download_url: &str,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    let _ = tx.send(AppUpdateEvent::Status("Downloading installer...".into()));

    let client = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(60))
        .build()?;

    let resp = client
        .get(download_url)
        .header(
            "User-Agent",
            format!("{}/{}", GITHUB_REPO, env!("CARGO_PKG_VERSION")),
        )
        .send()
        .await?
        .error_for_status()?;

    let total_size = resp.content_length().unwrap_or(0);
    let mut downloaded: u64 = 0;

    let temp_dir = std::env::temp_dir();
    let final_path = temp_dir.join(SETUP_ASSET_NAME);
    let part_path = temp_dir.join(format!("{}.part", SETUP_ASSET_NAME));

    let mut file = File::create(&part_path).await?;
    let mut stream = resp.bytes_stream();

    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res?;
        file.write_all(&chunk).await?;
        downloaded += chunk.len() as u64;
        if total_size > 0 {
            let _ = tx.send(AppUpdateEvent::Progress(
                (downloaded as f32 / total_size as f32).clamp(0.0, 1.0),
            ));
        }
    }

    file.flush().await?;
    drop(file);

    if final_path.exists() {
        let _ = tokio::fs::remove_file(&final_path).await;
    }
    tokio::fs::rename(&part_path, &final_path).await?;

    let _ = tx.send(AppUpdateEvent::Downloaded(final_path));
    Ok(())
}

pub fn sync_windows_startup_path_if_enabled() {
    if is_windows_startup_enabled() {
        let _ = set_windows_startup_enabled(true);
    }
}

#[cfg(windows)]
pub fn set_windows_startup_enabled(enable: bool) -> Result<(), String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run_key, _) = hkcu
        .create_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
        .map_err(|e| format!("Failed to open Windows Run registry key: {}", e))?;

    if enable {
        let exe_path = std::env::current_exe()
            .map_err(|e| format!("Failed to resolve executable path: {}", e))?;
        let exe_quoted = format!("\"{}\"", exe_path.display());
        run_key
            .set_value("AuraPro", &exe_quoted)
            .map_err(|e| format!("Failed to add startup entry: {}", e))?;
    } else {
        let _ = run_key.delete_value("AuraPro");
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set_windows_startup_enabled(_enable: bool) -> Result<(), String> {
    Ok(())
}

#[cfg(windows)]
pub fn is_windows_startup_enabled() -> bool {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;

    let Ok(hkcu) = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey("Software\\Microsoft\\Windows\\CurrentVersion\\Run")
    else {
        return false;
    };
    hkcu.get_value::<String, _>("AuraPro").is_ok()
}

#[cfg(not(windows))]
pub fn is_windows_startup_enabled() -> bool {
    false
}
