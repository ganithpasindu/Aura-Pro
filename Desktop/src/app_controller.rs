use crate::capture::{
    is_target_display_fullscreen, list_connected_displays, run_ambilight_stream,
    run_calibration_single_led_stream, run_white_calibration_stream, DisplayInfo,
};
use crate::config::{
    build_side_preview_items, load_layout_config, reset_layout_config, save_layout_config,
    Corner, Direction, LayoutConfig, PinSelection, Side, TuningConfig, STANDARD_PINS,
};
use crate::pin_manager::{
    build_and_validate_profile, build_led_udp_packet, layout_pin_mismatch_warning,
    notify_esp32_pin_config, parse_chunk_input, preview_draft_rows, PinRowDraft,
};
use crate::provision::{
    fast_target_from_cache, resolve_esp32_addr_with_cache, send_esp32_reset_message_fast,
    ProvisionController, ProvisionPollAction, AP_PASS, AP_SSID, ESP32_UDP_PORT,
};
use crate::update_app::{
    is_windows_startup_enabled, mark_whats_new_seen, prepare_whats_new_on_startup,
    set_windows_startup_enabled, AppUpdateController,
};
use crate::update_controller::{ControllerOtaManager, ControllerOtaStage};
use crate::window_tray::{copy_text_to_windows_clipboard, WindowTrayController};
use slint::{Image, Model, ModelRc, Rgba8Pixel, SharedPixelBuffer, Timer, TimerMode, VecModel};
use std::net::UdpSocket;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

slint::include_modules!();

const ESP32_WEB_FLASH_URL: &str = "https://ganithpasindu.github.io/Aura-Pro/#flash";

#[derive(Clone, Copy, PartialEq, Eq)]
enum ControlMode {
    Off,
    On,
    Auto,
}

impl ControlMode {
    fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::On => "on",
            Self::Auto => "auto",
        }
    }
}

struct StreamHandle {
    stop_flag: Arc<AtomicBool>,
    alive_flag: Arc<AtomicBool>,
    active_led_idx: Arc<AtomicUsize>,
    kind: &'static str,
    join: Option<thread::JoinHandle<()>>,
}

#[derive(Clone, Debug, PartialEq)]
struct CachedPreviewEntry {
    strip_idx: i32,
    visual_offset: f32,
}

#[derive(Default)]
struct UiSyncCache {
    displays_sig: String,
    pins_sig: String,
    profiles_sig: String,
    draft_rows_sig: String,
    wifi_sig: String,
    top_sig: String,
    bottom_sig: String,
    left_sig: String,
    right_sig: String,
    top_items: Vec<CachedPreviewEntry>,
    bottom_items: Vec<CachedPreviewEntry>,
    left_items: Vec<CachedPreviewEntry>,
    right_items: Vec<CachedPreviewEntry>,
}

struct AppModel {
    layout: LayoutConfig,
    current_screen: String,
    status_msg: String,
    pin_warning_msg: String,
    mode: ControlMode,
    displays: Vec<DisplayInfo>,
    selected_display_idx: usize,
    active_led: usize,
    in_initial_setup: bool,
    screen_before_color: String,
    screen_before_calibration: String,
    esp_connected: bool,
    esp_checking: bool,
    discovered_ip: Arc<Mutex<Option<String>>>,
    esp_connected_atomic: Arc<AtomicBool>,
    tuning_shared: Arc<Mutex<TuningConfig>>,
    layout_shared: Arc<Mutex<LayoutConfig>>,
    last_esp_check: Option<Instant>,
    last_fullscreen_check: Option<Instant>,
    last_keepalive_send: Option<Instant>,
    auto_was_fullscreen: bool,
    provision: ProvisionController,
    pm_view_mode: String,
    pm_editing_id: Option<String>,
    pm_draft_name: String,
    pm_draft_rows: Vec<PinRowDraft>,
    pm_error_msg: String,
    pm_info_msg: String,
    stream: Option<StreamHandle>,
    ui_cache: UiSyncCache,
}

struct ComputedRowRange {
    range_text: String,
    is_valid: bool,
}

fn open_external_url(url: &str) -> Result<(), String> {
    #[cfg(windows)]
    {
        std::process::Command::new("explorer")
            .arg(url)
            .spawn()
            .map_err(|e| format!("Failed to open browser: {}", e))?;
        return Ok(());
    }
    #[cfg(not(windows))]
    {
        let _ = url;
        Ok(())
    }
}

fn apply_app_window_icon(ui: &AppWindow) {
    let fallback_rgba = || -> Image {
        let size: u32 = 64;
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(size, size);
        let pixels = buf.make_mut_slice();
        for y in 0..size {
            for x in 0..size {
                let idx = (y * size + x) as usize;
                let border = x < 6 || x >= size - 6 || y < 6 || y >= size - 6;
                pixels[idx] = if border {
                    Rgba8Pixel {
                        r: 14,
                        g: 165,
                        b: 233,
                        a: 255,
                    }
                } else {
                    Rgba8Pixel {
                        r: 15,
                        g: 23,
                        b: 42,
                        a: 255,
                    }
                };
            }
        }
        Image::from_rgba8(buf)
    };

    let from_png_bytes = |bytes: &[u8]| -> Option<Image> {
        let img = image::load_from_memory(bytes).ok()?;
        let rgba = img.into_rgba8();
        let (w, h) = rgba.dimensions();
        let mut buf = SharedPixelBuffer::<Rgba8Pixel>::new(w, h);
        let raw = rgba.as_raw();
        let dst = buf.make_mut_bytes();
        if dst.len() == raw.len() {
            dst.copy_from_slice(raw);
            Some(Image::from_rgba8(buf))
        } else {
            None
        }
    };

    let icon = from_png_bytes(include_bytes!("../assets/icon.png"))
        .or_else(|| from_png_bytes(include_bytes!("../assets/icon.ico")))
        .unwrap_or_else(fallback_rgba);

    ui.set_app_icon(icon);
}

fn compute_row_ranges(rows: &[PinRowDraft]) -> Vec<ComputedRowRange> {
    rows.iter()
        .map(|row| match parse_chunk_input(&row.input) {
            Ok((start, end)) => {
                let len = end - start + 1;
                let range_text = if start == 1 {
                    format!("{} LEDs (#1..#{})", len, end)
                } else {
                    format!("{} LEDs (#{}..#{})", len, start, end)
                };
                ComputedRowRange {
                    range_text,
                    is_valid: true,
                }
            }
            Err(_) => ComputedRowRange {
                range_text: "Invalid".to_string(),
                is_valid: false,
            },
        })
        .collect()
}

pub fn run_slint_app() -> Result<(), slint::PlatformError> {
    let tokio_rt = Arc::new(
        tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime"),
    );

    let mut layout = load_layout_config().unwrap_or_else(|_| LayoutConfig::default());
    layout.sync_offsets();
    layout.validate_active_pin();

    let has_existing_setup =
        layout.setup_completed || (layout.total_leds() > 0 && layout.last_esp_ip.is_some());
    let whats_new_info = prepare_whats_new_on_startup(&mut layout);
    let _ = save_layout_config(&layout);

    let initial_screen = if whats_new_info.show_whats_new {
        "whats-new".to_string()
    } else if !has_existing_setup {
        "setup-ap".to_string()
    } else {
        "dashboard".to_string()
    };

    let startup_on = is_windows_startup_enabled();
    let displays = list_connected_displays();
    let initial_display_idx = if layout.display_index < displays.len() {
        layout.display_index
    } else {
        0
    };
    layout.display_index = initial_display_idx;
    if let Some(d) = displays.get(initial_display_idx) {
        layout.display_name = Some(d.name.clone());
    }

    let ui = AppWindow::new()?;
    apply_app_window_icon(&ui);

    ui.set_version_str(format!("Version {}", env!("CARGO_PKG_VERSION")).into());
    ui.set_old_version_str(whats_new_info.old_version.into());
    ui.set_new_version_str(whats_new_info.new_version.into());
    ui.set_release_notes_str(whats_new_info.release_notes.into());
    ui.set_startup_enabled(startup_on);

    let udp_socket = Arc::new(UdpSocket::bind("0.0.0.0:0").expect("Failed to bind UDP socket"));
    let _ = udp_socket.set_nonblocking(true);

    let initial_ip_arc = Arc::new(Mutex::new(layout.last_esp_ip.clone()));
    let initial_pin_warn = build_pin_warning(&layout, &initial_ip_arc);
    let initial_conn_atomic = Arc::new(AtomicBool::new(false));
    let initial_tuning_arc = Arc::new(Mutex::new(layout.tuning.clone()));
    let initial_layout_arc = Arc::new(Mutex::new(layout.clone()));

    let model = Arc::new(Mutex::new(AppModel {
        layout,
        current_screen: initial_screen.clone(),
        status_msg: "Ready.".to_string(),
        pin_warning_msg: initial_pin_warn,
        mode: ControlMode::Off,
        displays,
        selected_display_idx: initial_display_idx,
        active_led: 1,
        in_initial_setup: !has_existing_setup,
        screen_before_color: "dashboard".to_string(),
        screen_before_calibration: "led-setup".to_string(),
        esp_connected: false,
        esp_checking: false,
        discovered_ip: initial_ip_arc,
        esp_connected_atomic: initial_conn_atomic,
        tuning_shared: initial_tuning_arc,
        layout_shared: initial_layout_arc,
        last_esp_check: None,
        last_fullscreen_check: None,
        last_keepalive_send: None,
        auto_was_fullscreen: false,
        provision: ProvisionController::new(),
        pm_view_mode: "list".to_string(),
        pm_editing_id: None,
        pm_draft_name: String::new(),
        pm_draft_rows: vec![PinRowDraft {
            pin: 18,
            input: "10".to_string(),
        }],
        pm_error_msg: String::new(),
        pm_info_msg: String::new(),
        stream: None,
        ui_cache: UiSyncCache::default(),
    }));

    let app_update = Arc::new(Mutex::new(AppUpdateController::new()));
    let ctrl_ota = Arc::new(Mutex::new(ControllerOtaManager::new()));

    let pending_restore = Arc::new(AtomicBool::new(false));
    let pending_exit = Arc::new(AtomicBool::new(false));
    let tray_ctl = Arc::new(Mutex::new(WindowTrayController::new(
        pending_restore.clone(),
        pending_exit.clone(),
    )));

    {
        let mut m = model.lock().unwrap();
        let ota = ctrl_ota.lock().unwrap();
        if m.current_screen == "setup-ap" {
            m.in_initial_setup = true;
        }
        sync_shared_state(&m);
        sync_ui_from_model(&ui, &mut m, &ota);
    }

    trigger_controller_search(&model, true);

    wire_controller_and_nav_callbacks(&ui, &model, &ctrl_ota, &udp_socket);
    wire_led_and_calibration_callbacks(&ui, &model, &ctrl_ota, &udp_socket);
    wire_color_callbacks(&ui, &model, &ctrl_ota, &udp_socket);
    wire_pin_manager_callbacks(&ui, &model, &ctrl_ota);
    wire_settings_and_update_callbacks(
        &ui,
        &model,
        &app_update,
        &ctrl_ota,
        &tokio_rt,
        &udp_socket,
    );
    wire_setup_wizard_callbacks(&ui, &model, &ctrl_ota);

    let tick_timer = Timer::default();
    let ui_weak = ui.as_weak();
    let m_tick = model.clone();
    let upd_tick = app_update.clone();
    let ota_tick = ctrl_ota.clone();
    let sock_tick = udp_socket.clone();
    let tray_tick = tray_ctl.clone();
    let rest_tick = pending_restore.clone();
    let exit_tick = pending_exit.clone();

    tick_timer.start(TimerMode::Repeated, Duration::from_millis(33), move || {
        let Some(win) = ui_weak.upgrade() else {
            return;
        };

        let want_fs: bool;
        let mut need_stop_for_ota = false;
        let mut ota_status_msg: Option<String> = None;

        {
            let mut m = match m_tick.lock() {
                Ok(g) => g,
                Err(_) => return,
            };

            let tuning_copy = m.layout.tuning.clone();
            if let Ok(mut guard) = m.tuning_shared.lock() {
                *guard = tuning_copy;
            }
            sync_shared_state(&m);

            let maybe_disc_ip = m.discovered_ip.lock().ok().and_then(|d| d.clone());
            if let Some(ip) = maybe_disc_ip {
                m.layout.last_esp_ip = Some(ip);
            }
            if m.esp_connected_atomic.load(Ordering::Relaxed) {
                m.esp_connected = true;
            }

            let mut prov_status: Option<String> = None;
            let mut prov_reconnect_ready = false;
            m.provision.poll(|action| match action {
                ProvisionPollAction::Status(s) => prov_status = Some(s),
                ProvisionPollAction::ReconnectReady => prov_reconnect_ready = true,
            });
            if let Some(s) = prov_status {
                m.status_msg = s;
            }
            if prov_reconnect_ready {
                m.current_screen = "setup-reconnect".to_string();
            }

            let ota_updating_now = if let Ok(mut ota) = ota_tick.lock() {
                ota.poll(|msg| {
                    ota_status_msg = Some(msg);
                });
                if ota.updating {
                    need_stop_for_ota = true;
                }
                ota.updating
            } else {
                false
            };

            if let Some(s) = ota_status_msg {
                m.status_msg = s;
            }

            if need_stop_for_ota {
                stop_stream_handle(&mut m.stream);
                send_off_packet(&sock_tick, &m);
            }

            if !m.esp_connected && !m.esp_checking {
                let due = m
                    .last_esp_check
                    .map(|t| t.elapsed() >= Duration::from_secs(6))
                    .unwrap_or(true);
                if due && m.current_screen != "setup-ap" && m.current_screen != "setup-wifi" {
                    m.esp_checking = true;
                    m.last_esp_check = Some(Instant::now());
                    let m_bg = m_tick.clone();
                    let cached_ip = m.layout.last_esp_ip.clone();
                    thread::spawn(move || {
                        let found = resolve_esp32_addr_with_cache(cached_ip.as_deref());
                        if let Ok(mut guard) = m_bg.lock() {
                            guard.esp_checking = false;
                            if let Some(addr) = found {
                                let ip_s = addr.ip().to_string();
                                guard.esp_connected = true;
                                guard.esp_connected_atomic.store(true, Ordering::Relaxed);
                                guard.layout.last_esp_ip = Some(ip_s.clone());
                                if let Ok(mut d) = guard.discovered_ip.lock() {
                                    *d = Some(ip_s);
                                }
                            } else {
                                guard.esp_connected = false;
                                guard.esp_connected_atomic.store(false, Ordering::Relaxed);
                            }
                        }
                    });
                }
            }

            if m.mode == ControlMode::Auto && !ota_updating_now {
                let fs_due = m
                    .last_fullscreen_check
                    .map(|t| t.elapsed() >= Duration::from_millis(350))
                    .unwrap_or(true);
                if fs_due {
                    m.last_fullscreen_check = Some(Instant::now());
                    let is_fs = is_target_display_fullscreen(m.selected_display_idx);
                    if is_fs != m.auto_was_fullscreen {
                        m.auto_was_fullscreen = is_fs;
                        if is_fs {
                            m.status_msg = "Fullscreen detected — live sync active.".to_string();
                        } else {
                            stop_stream_handle(&mut m.stream);
                            send_off_packet(&sock_tick, &m);
                            m.status_msg = "Auto mode waiting for fullscreen...".to_string();
                        }
                    }
                }
            } else {
                m.auto_was_fullscreen = false;
                m.last_fullscreen_check = None;
            }

            reconcile_stream(&mut m, ota_updating_now);

            if m.mode == ControlMode::Auto && !ota_updating_now && !m.auto_was_fullscreen {
                let due = m
                    .last_keepalive_send
                    .map(|t| t.elapsed() >= Duration::from_secs(2))
                    .unwrap_or(true);
                if due {
                    send_off_packet(&sock_tick, &m);
                    m.last_keepalive_send = Some(Instant::now());
                }
            }

            want_fs = m.current_screen == "calibration"
                || (m.current_screen == "color" && win.get_tuning_fullscreen());

            if let Ok(ota) = ota_tick.lock() {
                sync_ui_from_model(&win, &mut m, &ota);
            }
        }

        let mut upd_status_msg: Option<String> = None;
        let mut upd_stop_stream = false;
        if let Ok(mut upd) = upd_tick.lock() {
            upd.poll(
                |status| {
                    upd_status_msg = Some(status);
                },
                || {
                    upd_stop_stream = true;
                },
            );
            win.set_app_checking(upd.checking);
            win.set_app_checked_once(upd.checked_once);
            win.set_app_update_available(upd.update_available);
            win.set_app_available_version(upd.available_version_str.clone().into());
            win.set_app_updating(upd.updating);
            win.set_app_downloaded_ready(upd.downloaded_ready);
            win.set_app_update_progress(upd.progress);
            win.set_app_update_status(upd.status_message.clone().into());
        }

        if upd_stop_stream || upd_status_msg.is_some() {
            if let Ok(mut guard) = m_tick.lock() {
                if upd_stop_stream {
                    stop_stream_handle(&mut guard.stream);
                    send_off_packet(&sock_tick, &guard);
                }
                if let Some(s) = upd_status_msg {
                    guard.status_msg = s;
                    win.set_status_msg(guard.status_msg.clone().into());
                }
            }
        }

        if let Ok(mut tray) = tray_tick.lock() {
            tray.sync_fullscreen(want_fs);
            let mut tray_stop = false;
            tray.handle_tray_events(&rest_tick, &exit_tick, || {
                tray_stop = true;
            });
            if tray_stop {
                if let Ok(mut guard) = m_tick.lock() {
                    stop_stream_handle(&mut guard.stream);
                    send_off_packet(&sock_tick, &guard);
                }
            }
        }
    });

    ui.run()?;
    Ok(())
}

fn sync_shared_state(m: &AppModel) {
    if let Ok(mut g) = m.layout_shared.lock() {
        *g = m.layout.clone();
    }
}

fn resolve_known_ip(layout: &LayoutConfig, discovered_ip: &Arc<Mutex<Option<String>>>) -> String {
    if let Ok(g) = discovered_ip.lock() {
        if let Some(ip) = g.as_ref() {
            if !ip.trim().is_empty() {
                return ip.trim().to_string();
            }
        }
    }
    layout.last_esp_ip.clone().unwrap_or_default()
}

fn build_pin_warning(layout: &LayoutConfig, discovered_ip: &Arc<Mutex<Option<String>>>) -> String {
    let dummy_cfg = crate::config::AppConfig {
        esp32_ip: resolve_known_ip(layout, discovered_ip),
        layout: layout.clone(),
    };
    layout_pin_mismatch_warning(&dummy_cfg)
}

fn stop_stream_handle(slot: &mut Option<StreamHandle>) {
    if let Some(mut handle) = slot.take() {
        handle.stop_flag.store(true, Ordering::SeqCst);
        if let Some(jh) = handle.join.take() {
            let stop_check = handle.stop_flag.clone();
            let alive_check = handle.alive_flag.clone();
            if !stop_check.load(Ordering::SeqCst) {
                stop_check.store(true, Ordering::SeqCst);
            }
            if !alive_check.load(Ordering::Relaxed) || jh.is_finished() {
                let _ = jh.join();
            } else {
                thread::spawn(move || {
                    let _ = jh.join();
                });
            }
        }
    }
}

fn reconcile_stream(m: &mut AppModel, ota_updating: bool) {
    if ota_updating {
        stop_stream_handle(&mut m.stream);
        return;
    }

    let led_count = m.layout.total_leds();
    if led_count == 0 {
        stop_stream_handle(&mut m.stream);
        return;
    }

    let active_0 = (m.active_led.max(1) - 1) % led_count;
    if let Some(existing) = m.stream.as_ref() {
        if existing.alive_flag.load(Ordering::Relaxed) {
            existing.active_led_idx.store(active_0, Ordering::Relaxed);
        }
    }

    let auto_active = m.mode == ControlMode::Auto && m.auto_was_fullscreen;

    let desired_kind: Option<&'static str> = if m.current_screen == "calibration" {
        Some("single_led")
    } else if m.current_screen == "color" {
        Some("white_cal")
    } else if m.mode == ControlMode::On || auto_active {
        Some("ambilight")
    } else {
        None
    };

    let Some(kind) = desired_kind else {
        stop_stream_handle(&mut m.stream);
        return;
    };

    let already_running = m
        .stream
        .as_ref()
        .map(|s| s.kind == kind && s.alive_flag.load(Ordering::Relaxed))
        .unwrap_or(false);

    if already_running {
        return;
    }

    stop_stream_handle(&mut m.stream);

    let stop_flag = Arc::new(AtomicBool::new(false));
    let alive_flag = Arc::new(AtomicBool::new(false));
    let active_led_idx = Arc::new(AtomicUsize::new(active_0));

    let ip_for_target = resolve_known_ip(&m.layout, &m.discovered_ip);
    let cached_ip = if ip_for_target.is_empty() {
        m.layout.last_esp_ip.clone()
    } else {
        Some(ip_for_target)
    };
    let target = fast_target_from_cache(cached_ip.as_deref());
    let discovered_ip = m.discovered_ip.clone();
    let esp_connected = m.esp_connected_atomic.clone();
    let tuning_shared = m.tuning_shared.clone();
    let layout_shared = m.layout_shared.clone();
    let layout_clone = m.layout.clone();

    let stop_w = stop_flag.clone();
    let alive_w = alive_flag.clone();
    let active_w = active_led_idx.clone();

    let jh = thread::spawn(move || {
        alive_w.store(true, Ordering::SeqCst);
        match kind {
            "single_led" => {
                let _ = run_calibration_single_led_stream(
                    target,
                    cached_ip,
                    discovered_ip,
                    esp_connected,
                    led_count,
                    layout_shared,
                    active_w,
                    stop_w,
                );
            }
            "white_cal" => {
                let _ = run_white_calibration_stream(
                    target,
                    cached_ip,
                    discovered_ip,
                    esp_connected,
                    led_count,
                    layout_shared,
                    tuning_shared,
                    stop_w,
                );
            }
            _ => {
                let _ = run_ambilight_stream(
                    target,
                    cached_ip,
                    discovered_ip,
                    esp_connected,
                    layout_clone,
                    layout_shared,
                    tuning_shared,
                    stop_w,
                    alive_w.clone(),
                );
            }
        }
        alive_w.store(false, Ordering::SeqCst);
    });

    m.stream = Some(StreamHandle {
        stop_flag,
        alive_flag,
        active_led_idx,
        kind,
        join: Some(jh),
    });
}

fn send_off_packet(sock: &UdpSocket, m: &AppModel) {
    let max_custom_end = match &m.layout.active_pin {
        PinSelection::Custom { profile_id } => m
            .layout
            .custom_pin_profiles
            .iter()
            .find(|p| &p.id == profile_id)
            .and_then(|prof| prof.chunks.iter().map(|c| c.end).max())
            .unwrap_or(0),
        PinSelection::Standard { .. } => 0,
    };
    let n = m.layout.total_leds().max(max_custom_end).max(1);
    let frame = vec![(0_u8, 0_u8, 0_u8); n];
    let packet = build_led_udp_packet(
        &m.layout.active_pin,
        &m.layout.custom_pin_profiles,
        &frame,
    );
    let ip_str = resolve_known_ip(&m.layout, &m.discovered_ip);
    let target = fast_target_from_cache(if ip_str.is_empty() {
        None
    } else {
        Some(ip_str.as_str())
    });
    let _ = sock.send_to(&packet, target);
}

fn notify_pin_change(m: &AppModel) {
    let ip_str = resolve_known_ip(&m.layout, &m.discovered_ip);
    if ip_str.trim().is_empty() {
        return;
    }
    let cfg = crate::config::AppConfig {
        esp32_ip: ip_str,
        layout: m.layout.clone(),
    };
    notify_esp32_pin_config(&cfg);
}

fn trigger_controller_search(model: &Arc<Mutex<AppModel>>, force_fresh: bool) {
    let cached_ip = {
        let Ok(mut m) = model.lock() else { return };
        if m.esp_checking {
            return;
        }
        m.esp_checking = true;
        m.last_esp_check = Some(Instant::now());
        m.status_msg = "Searching for controller...".to_string();
        if force_fresh {
            None
        } else {
            let known = resolve_known_ip(&m.layout, &m.discovered_ip);
            if known.is_empty() {
                None
            } else {
                Some(known)
            }
        }
    };

    let m_bg = model.clone();
    thread::spawn(move || {
        let found = resolve_esp32_addr_with_cache(cached_ip.as_deref());
        if let Ok(mut m) = m_bg.lock() {
            m.esp_checking = false;
            if let Some(addr) = found {
                let ip_s = addr.ip().to_string();
                m.esp_connected = true;
                m.esp_connected_atomic.store(true, Ordering::Relaxed);
                m.layout.last_esp_ip = Some(ip_s.clone());
                if let Ok(mut d) = m.discovered_ip.lock() {
                    *d = Some(ip_s.clone());
                }
                m.status_msg = format!("Controller connected ({}).", ip_s);
            } else {
                m.esp_connected = false;
                m.esp_connected_atomic.store(false, Ordering::Relaxed);
                m.status_msg = "Controller disconnected.".to_string();
            }
        }
    });
}

fn dock_index_for_screen(screen: &str) -> i32 {
    match screen {
        "controller" | "esp32" => 0,
        "color" => 1,
        "led-setup" => 2,
        "dashboard" => 3,
        "pin-manager" => 4,
        "add" => 5,
        "settings" => 6,
        _ => 3,
    }
}

fn wire_controller_and_nav_callbacks(
    ui: &AppWindow,
    model: &Arc<Mutex<AppModel>>,
    ctrl_ota: &Arc<Mutex<ControllerOtaManager>>,
    udp_socket: &Arc<UdpSocket>,
) {
    {
        let m_arc = model.clone();
        ui.on_search_controller(move || {
            trigger_controller_search(&m_arc, false);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        let sock_arc = udp_socket.clone();
        ui.on_set_control_state(move |state_str| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            match state_str.as_str() {
                "on" => {
                    m.mode = ControlMode::On;
                    m.auto_was_fullscreen = false;
                    m.status_msg = "Screen capture live sync ON.".to_string();
                }
                "auto" => {
                    m.mode = ControlMode::Auto;
                    let is_fs = is_target_display_fullscreen(m.selected_display_idx);
                    m.auto_was_fullscreen = is_fs;
                    m.last_fullscreen_check = Some(Instant::now());
                    if !is_fs {
                        stop_stream_handle(&mut m.stream);
                        send_off_packet(&sock_arc, &m);
                        m.status_msg = "Auto mode waiting for fullscreen...".to_string();
                    } else {
                        m.status_msg = "Auto mode active (fullscreen detected).".to_string();
                    }
                }
                _ => {
                    m.mode = ControlMode::Off;
                    m.auto_was_fullscreen = false;
                    stop_stream_handle(&mut m.stream);
                    send_off_packet(&sock_arc, &m);
                    m.status_msg = "Controller set to OFF.".to_string();
                }
            }
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        ui.on_brightness_changed(move || {
            let Some(win) = ui_w.upgrade() else { return };
            if let Ok(mut m) = m_arc.lock() {
                let b = win.get_brightness().clamp(0.0, 1.5);
                m.layout.tuning.brightness = b;
                let tuning_copy = m.layout.tuning.clone();
                if let Ok(mut guard) = m.tuning_shared.lock() {
                    *guard = tuning_copy;
                }
                let _ = save_layout_config(&m.layout);
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_dock_item_selected(move |idx| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let next_screen = match idx {
                0 => "controller",
                1 => {
                    if m.current_screen != "color" {
                        m.screen_before_color = m.current_screen.clone();
                    }
                    "color"
                }
                2 => "led-setup",
                3 => "dashboard",
                4 => "pin-manager",
                5 => "add",
                6 => "settings",
                _ => "dashboard",
            };
            if next_screen != "color" {
                win.set_tuning_fullscreen(false);
            }
            m.current_screen = next_screen.to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_open_dashboard(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            win.set_tuning_fullscreen(false);
            m.current_screen = "dashboard".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_open_led_setup(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "led-setup".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_open_color(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if m.current_screen != "color" {
                m.screen_before_color = m.current_screen.clone();
            }
            m.current_screen = "color".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_open_pin_manager(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "pin-manager".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_open_settings(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "settings".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_check_controller_update(move || {
            let cached_ip = m_arc
                .lock()
                .ok()
                .map(|m| resolve_known_ip(&m.layout, &m.discovered_ip))
                .filter(|s| !s.is_empty());
            if let Ok(mut ota) = ota_arc.lock() {
                ota.check_updates(cached_ip);
            }
        });
    }

    {
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        let sock_arc = udp_socket.clone();
        ui.on_start_controller_update(move || {
            let cached_ip = {
                let Ok(mut m) = m_arc.lock() else { return };
                stop_stream_handle(&mut m.stream);
                send_off_packet(&sock_arc, &m);
                m.status_msg = "Starting controller firmware update...".to_string();
                let known = resolve_known_ip(&m.layout, &m.discovered_ip);
                if known.is_empty() {
                    None
                } else {
                    Some(known)
                }
            };
            if let Ok(mut ota) = ota_arc.lock() {
                ota.start_update(cached_ip, || {});
            }
        });
    }

    {
        let m_arc = model.clone();
        ui.on_open_esp32_web_flash(move || {
            let res = open_external_url(ESP32_WEB_FLASH_URL);
            if let Ok(mut m) = m_arc.lock() {
                m.status_msg = match res {
                    Ok(()) => format!("Opened ESP32 Web Flash: {}", ESP32_WEB_FLASH_URL),
                    Err(e) => e,
                };
            }
        });
    }
}

fn wire_led_and_calibration_callbacks(
    ui: &AppWindow,
    model: &Arc<Mutex<AppModel>>,
    ctrl_ota: &Arc<Mutex<ControllerOtaManager>>,
    udp_socket: &Arc<UdpSocket>,
) {
    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_refresh_displays(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.displays = list_connected_displays();
            if m.layout.display_index < m.displays.len() {
                m.selected_display_idx = m.layout.display_index;
            } else {
                m.selected_display_idx = 0;
                m.layout.display_index = 0;
            }
            if let Some(d) = m.displays.get(m.selected_display_idx) {
                m.layout.display_name = Some(d.name.clone());
            }
            m.status_msg = format!("Refreshed {} displays.", m.displays.len());
            sync_shared_state(&m);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_display_selected(move |idx| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if idx >= 0 && (idx as usize) < m.displays.len() {
                let u = idx as usize;
                m.selected_display_idx = u;
                m.layout.display_index = u;
                m.layout.display_name = Some(m.displays[u].name.clone());
                sync_shared_state(&m);
                let _ = save_layout_config(&m.layout);
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pin_option_selected(move |idx| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if idx >= 0 {
                let u_idx = idx as usize;
                if u_idx < STANDARD_PINS.len() {
                    m.layout.active_pin = PinSelection::Standard {
                        pin: STANDARD_PINS[u_idx],
                    };
                } else {
                    let p_idx = u_idx - STANDARD_PINS.len();
                    if let Some(prof) = m.layout.custom_pin_profiles.get(p_idx) {
                        m.layout.active_pin = PinSelection::Custom {
                            profile_id: prof.id.clone(),
                        };
                    }
                }
                m.pin_warning_msg = build_pin_warning(&m.layout, &m.discovered_ip);
                sync_shared_state(&m);
                notify_pin_change(&m);
                let _ = save_layout_config(&m.layout);
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_begin_edit_side(move |side| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let cur_val = match side.as_str() {
                "Top" => m.layout.top,
                "Bottom" => m.layout.bottom,
                "Left" => m.layout.left,
                "Right" => m.layout.right,
                _ => return,
            };
            win.set_editing_side_label(side);
            win.set_side_input_text(format!("{}", cur_val).into());
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_apply_side_edit(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let side = win.get_editing_side_label().to_string();
            if let Ok(val) = win.get_side_input_text().trim().parse::<usize>() {
                let clamped = val.min(120);
                match side.as_str() {
                    "Top" => m.layout.top = clamped,
                    "Bottom" => m.layout.bottom = clamped,
                    "Left" => m.layout.left = clamped,
                    "Right" => m.layout.right = clamped,
                    _ => {}
                }
                m.layout.sync_offsets();
                m.pin_warning_msg = build_pin_warning(&m.layout, &m.discovered_ip);
                sync_shared_state(&m);
                let _ = save_layout_config(&m.layout);
            }
            win.set_editing_side_label("".into());
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_cancel_side_edit(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            win.set_editing_side_label("".into());
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_set_start_corner(move |corner| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.layout.start_corner = match corner.as_str() {
                "Top-Right" => Corner::TopRight,
                "Bottom-Right" => Corner::BottomRight,
                "Bottom-Left" => Corner::BottomLeft,
                _ => Corner::TopLeft,
            };
            sync_shared_state(&m);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_set_direction(move |dir| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.layout.direction = if dir.as_str() == "counter-clockwise" {
                Direction::CounterClockwise
            } else {
                Direction::Clockwise
            };
            sync_shared_state(&m);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_open_calibration(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if m.current_screen != "calibration" {
                m.screen_before_calibration = m.current_screen.clone();
            }
            m.layout.sync_offsets();
            m.active_led = 1;
            m.current_screen = "calibration".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_select_led(move |strip_idx| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let total = m.layout.total_leds().max(1);
            let clamped = (strip_idx.max(0) as usize).min(total - 1);
            m.active_led = clamped + 1;
            if let Some(s) = m.stream.as_ref() {
                s.active_led_idx.store(clamped, Ordering::Relaxed);
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_prev_led(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let total = m.layout.total_leds().max(1);
            if m.active_led <= 1 {
                m.active_led = total;
            } else {
                m.active_led -= 1;
            }
            if let Some(s) = m.stream.as_ref() {
                s.active_led_idx.store(m.active_led - 1, Ordering::Relaxed);
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_next_led(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let total = m.layout.total_leds().max(1);
            if m.active_led >= total {
                m.active_led = 1;
            } else {
                m.active_led += 1;
            }
            if let Some(s) = m.stream.as_ref() {
                s.active_led_idx.store(m.active_led - 1, Ordering::Relaxed);
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_move_minus(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.layout.sync_offsets();
            let idx = (m.active_led.max(1) - 1).min(m.layout.led_offsets.len().saturating_sub(1));
            if let Some(off) = m.layout.led_offsets.get_mut(idx) {
                *off = (*off - 0.025).clamp(-0.5, 0.5);
            }
            sync_shared_state(&m);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_move_plus(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.layout.sync_offsets();
            let idx = (m.active_led.max(1) - 1).min(m.layout.led_offsets.len().saturating_sub(1));
            if let Some(off) = m.layout.led_offsets.get_mut(idx) {
                *off = (*off + 0.025).clamp(-0.5, 0.5);
            }
            sync_shared_state(&m);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_back_from_calibration(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let target = if m.screen_before_calibration.is_empty() {
                "led-setup".to_string()
            } else {
                m.screen_before_calibration.clone()
            };
            m.current_screen = target;
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        let sock_arc = udp_socket.clone();
        ui.on_exit_calibration(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "dashboard".to_string();
            sync_shared_state(&m);
            reconcile_stream(&mut m, ota.updating);
            if m.mode == ControlMode::Off {
                send_off_packet(&sock_arc, &m);
            }
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }
}

fn wire_color_callbacks(
    ui: &AppWindow,
    model: &Arc<Mutex<AppModel>>,
    ctrl_ota: &Arc<Mutex<ControllerOtaManager>>,
    udp_socket: &Arc<UdpSocket>,
) {
    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        ui.on_tuning_changed(move || {
            let Some(win) = ui_w.upgrade() else { return };
            if let Ok(mut m) = m_arc.lock() {
                m.layout.tuning.brightness = win.get_brightness().clamp(0.0, 1.5);
                m.layout.tuning.gamma = win.get_gamma().clamp(1.0, 3.5);
                m.layout.tuning.wb_r = win.get_wb_r().clamp(0.0, 2.0);
                m.layout.tuning.wb_g = win.get_wb_g().clamp(0.0, 2.0);
                m.layout.tuning.wb_b = win.get_wb_b().clamp(0.0, 2.0);
                let tuning_copy = m.layout.tuning.clone();
                if let Ok(mut guard) = m.tuning_shared.lock() {
                    *guard = tuning_copy;
                }
                let _ = save_layout_config(&m.layout);
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_reset_tuning(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.layout.tuning.brightness = 1.0;
            m.layout.tuning.gamma = 2.2;
            m.layout.tuning.wb_r = 1.0;
            m.layout.tuning.wb_g = 1.0;
            m.layout.tuning.wb_b = 1.0;
            let tuning_copy = m.layout.tuning.clone();
            if let Ok(mut guard) = m.tuning_shared.lock() {
                *guard = tuning_copy;
            }
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        let sock_arc = udp_socket.clone();
        ui.on_toggle_fullscreen(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let next_fs = !win.get_tuning_fullscreen();
            win.set_tuning_fullscreen(next_fs);
            let _ = &sock_arc;
            m.last_keepalive_send = Some(Instant::now());
            reconcile_stream(&mut m, ota.updating);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }
}

fn wire_pin_manager_callbacks(
    ui: &AppWindow,
    model: &Arc<Mutex<AppModel>>,
    ctrl_ota: &Arc<Mutex<ControllerOtaManager>>,
) {
    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_open_add_pin(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.pm_view_mode = "add".to_string();
            m.pm_editing_id = None;
            m.pm_draft_name.clear();
            m.pm_draft_rows = vec![PinRowDraft {
                pin: 18,
                input: "10".to_string(),
            }];
            m.pm_error_msg.clear();
            m.pm_info_msg.clear();
            m.ui_cache.draft_rows_sig.clear();
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_edit_profile(move |id| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if let Some(prof) = m
                .layout
                .custom_pin_profiles
                .iter()
                .find(|p| p.id == id.as_str())
                .cloned()
            {
                m.pm_view_mode = "edit".to_string();
                m.pm_editing_id = Some(prof.id);
                m.pm_draft_name = prof.name;
                m.pm_draft_rows = if prof.chunks.is_empty() {
                    vec![PinRowDraft {
                        pin: 18,
                        input: "10".to_string(),
                    }]
                } else {
                    prof.chunks
                        .into_iter()
                        .map(|ch| PinRowDraft {
                            pin: ch.pin,
                            input: ch.label(),
                        })
                        .collect()
                };
                m.pm_error_msg.clear();
                m.pm_info_msg.clear();
                m.ui_cache.draft_rows_sig.clear();
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_delete_profile(move |id| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let is_active = matches!(
                &m.layout.active_pin,
                PinSelection::Custom { profile_id } if profile_id == id.as_str()
            );
            if is_active {
                m.pm_info_msg = "Cannot delete an active pin profile.".to_string();
            } else {
                m.layout
                    .custom_pin_profiles
                    .retain(|p| p.id != id.as_str());
                m.pm_info_msg.clear();
                sync_shared_state(&m);
                let _ = save_layout_config(&m.layout);
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_back_to_list(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.pm_view_mode = "list".to_string();
            m.pm_editing_id = None;
            m.pm_error_msg.clear();
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        ui.on_pm_draft_name_changed(move |val| {
            let Some(win) = ui_w.upgrade() else { return };
            if let Ok(mut m) = m_arc.lock() {
                m.pm_draft_name = val.to_string();
                m.pm_error_msg.clear();
                win.set_pm_error_msg("".into());
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_add_row(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            let default_pin = m.pm_draft_rows.last().map(|r| r.pin).unwrap_or(18);
            m.pm_draft_rows.push(PinRowDraft {
                pin: default_pin,
                input: "10".to_string(),
            });
            m.ui_cache.draft_rows_sig.clear();
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_remove_row(move |idx| {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if m.pm_draft_rows.len() > 1 && idx >= 0 && (idx as usize) < m.pm_draft_rows.len() {
                m.pm_draft_rows.remove(idx as usize);
            }
            m.ui_cache.draft_rows_sig.clear();
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        ui.on_pm_row_pin_changed(move |row_idx, p_idx| {
            let Some(win) = ui_w.upgrade() else { return };
            if let Ok(mut m) = m_arc.lock() {
                if row_idx < 0 || (row_idx as usize) >= m.pm_draft_rows.len() {
                    return;
                }
                let r_i = row_idx as usize;
                let clamped = p_idx.clamp(0, (STANDARD_PINS.len() as i32) - 1) as usize;
                m.pm_draft_rows[r_i].pin = STANDARD_PINS[clamped];

                let computed = compute_row_ranges(&m.pm_draft_rows);
                let previews = preview_draft_rows(
                    &m.pm_draft_rows,
                    &m.layout.custom_pin_profiles,
                    m.pm_editing_id.as_deref(),
                );
                let comp = computed.get(r_i);
                let prev = previews.get(r_i);

                if let Some(vec_model) = win
                    .get_pm_draft_rows()
                    .as_any()
                    .downcast_ref::<VecModel<PinRowItem>>()
                {
                    if let Some(mut cur_row) = vec_model.row_data(r_i) {
                        cur_row.pin_idx = clamped as i32;
                        cur_row.range_text = comp
                            .map(|c| c.range_text.clone())
                            .unwrap_or_else(|| format!("GPIO {}", m.pm_draft_rows[r_i].pin))
                            .into();
                        cur_row.used_text = prev
                            .map(|x| x.used_text.clone())
                            .unwrap_or_default()
                            .into();
                        cur_row.is_valid = comp.map(|c| c.is_valid).unwrap_or(false);
                        vec_model.set_row_data(r_i, cur_row);
                    }
                }
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        ui.on_pm_row_input_changed(move |row_idx, val| {
            let Some(win) = ui_w.upgrade() else { return };
            if let Ok(mut m) = m_arc.lock() {
                if row_idx < 0 || (row_idx as usize) >= m.pm_draft_rows.len() {
                    return;
                }
                let r_i = row_idx as usize;
                m.pm_draft_rows[r_i].input = val.to_string();
                m.pm_error_msg.clear();
                win.set_pm_error_msg("".into());

                let computed = compute_row_ranges(&m.pm_draft_rows);
                let previews = preview_draft_rows(
                    &m.pm_draft_rows,
                    &m.layout.custom_pin_profiles,
                    m.pm_editing_id.as_deref(),
                );
                let comp = computed.get(r_i);
                let prev = previews.get(r_i);

                // `input_text` LineEdit එකේ focus/selection reset නොවන ලෙස metadata පමණක් update කරයි
                if let Some(vec_model) = win
                    .get_pm_draft_rows()
                    .as_any()
                    .downcast_ref::<VecModel<PinRowItem>>()
                {
                    if let Some(mut cur_row) = vec_model.row_data(r_i) {
                        cur_row.range_text = comp
                            .map(|c| c.range_text.clone())
                            .unwrap_or_else(|| format!("GPIO {}", m.pm_draft_rows[r_i].pin))
                            .into();
                        cur_row.used_text = prev
                            .map(|x| x.used_text.clone())
                            .unwrap_or_default()
                            .into();
                        cur_row.is_valid = comp.map(|c| c.is_valid).unwrap_or(false);
                        vec_model.set_row_data(r_i, cur_row);
                    }
                }
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_pm_save_profile(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();

            let built = build_and_validate_profile(
                &m.pm_draft_name,
                &m.pm_draft_rows,
                &m.layout.custom_pin_profiles,
                m.pm_editing_id.as_deref(),
            );

            match built {
                Ok(new_prof) => {
                    let saved_id = new_prof.id.clone();
                    if let Some(existing) = m
                        .layout
                        .custom_pin_profiles
                        .iter_mut()
                        .find(|p| p.id == new_prof.id)
                    {
                        *existing = new_prof;
                    } else {
                        m.layout.custom_pin_profiles.push(new_prof);
                    }
                    m.layout.active_pin = PinSelection::Custom {
                        profile_id: saved_id,
                    };
                    m.pm_view_mode = "list".to_string();
                    m.pm_editing_id = None;
                    m.pm_error_msg.clear();
                    m.pin_warning_msg = build_pin_warning(&m.layout, &m.discovered_ip);
                    sync_shared_state(&m);
                    notify_pin_change(&m);
                    let _ = save_layout_config(&m.layout);
                }
                Err(err_msg) => {
                    m.pm_error_msg = err_msg;
                }
            }

            sync_ui_from_model(&win, &mut m, &ota);
        });
    }
}

fn wire_settings_and_update_callbacks(
    ui: &AppWindow,
    model: &Arc<Mutex<AppModel>>,
    app_update: &Arc<Mutex<AppUpdateController>>,
    ctrl_ota: &Arc<Mutex<ControllerOtaManager>>,
    tokio_rt: &Arc<tokio::runtime::Runtime>,
    udp_socket: &Arc<UdpSocket>,
) {
    {
        let rt_c = tokio_rt.clone();
        let upd_c = app_update.clone();
        ui.on_check_app_update(move || {
            if let Ok(mut upd) = upd_c.lock() {
                upd.check_for_update(&rt_c);
            }
        });
    }

    {
        let rt_d = tokio_rt.clone();
        let upd_d = app_update.clone();
        ui.on_download_app_update(move || {
            if let Ok(mut upd) = upd_d.lock() {
                upd.start_download(&rt_d);
            }
        });
    }

    {
        let upd_i = app_update.clone();
        let m_i = model.clone();
        let sock_i = udp_socket.clone();
        ui.on_install_app_update(move || {
            if let Ok(mut guard) = m_i.lock() {
                stop_stream_handle(&mut guard.stream);
                send_off_packet(&sock_i, &guard);
            }
            if let Ok(mut upd) = upd_i.lock() {
                upd.install_downloaded(|_msg| {}, || {});
            }
        });
    }

    {
        let m_s = model.clone();
        ui.on_toggle_startup(move |enabled| match set_windows_startup_enabled(enabled) {
            Ok(()) => {
                if let Ok(mut guard) = m_s.lock() {
                    guard.status_msg = if enabled {
                        "Windows startup enabled.".to_string()
                    } else {
                        "Windows startup disabled.".to_string()
                    };
                }
            }
            Err(e) => {
                if let Ok(mut guard) = m_s.lock() {
                    guard.status_msg = e;
                }
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_r = model.clone();
        let ota_r = ctrl_ota.clone();
        let sock_r = udp_socket.clone();
        ui.on_trigger_reset(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_r.lock().unwrap();
            let ota = ota_r.lock().unwrap();
            m.mode = ControlMode::Off;
            m.auto_was_fullscreen = false;
            stop_stream_handle(&mut m.stream);
            send_off_packet(&sock_r, &m);
            let known_ip = resolve_known_ip(&m.layout, &m.discovered_ip);
            send_esp32_reset_message_fast(if known_ip.is_empty() {
                None
            } else {
                Some(known_ip.as_str())
            });
            let mut fresh = reset_layout_config().unwrap_or_else(|_| LayoutConfig::default());
            fresh.setup_completed = false;
            let _ = save_layout_config(&fresh);
            m.layout = fresh;
            if let Ok(mut d) = m.discovered_ip.lock() {
                *d = None;
            }
            m.in_initial_setup = true;
            m.current_screen = "setup-ap".to_string();
            m.pin_warning_msg = build_pin_warning(&m.layout, &m.discovered_ip);
            m.status_msg = "Setup reset.".to_string();
            sync_shared_state(&m);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_wn = model.clone();
        let ota_wn = ctrl_ota.clone();
        ui.on_dismiss_whats_new(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_wn.lock().unwrap();
            let ota = ota_wn.lock().unwrap();
            mark_whats_new_seen(&mut m.layout);
            m.current_screen = if m.in_initial_setup {
                "setup-ap".to_string()
            } else {
                "dashboard".to_string()
            };
            sync_shared_state(&m);
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }
}

fn wire_setup_wizard_callbacks(
    ui: &AppWindow,
    model: &Arc<Mutex<AppModel>>,
    ctrl_ota: &Arc<Mutex<ControllerOtaManager>>,
) {
    {
        let m_arc = model.clone();
        ui.on_copy_ap_pass(move || {
            let res = copy_text_to_windows_clipboard(AP_PASS);
            if let Ok(mut m) = m_arc.lock() {
                m.status_msg = match res {
                    Ok(()) => format!("Copied AP password ({}) to clipboard.", AP_PASS),
                    Err(e) => format!("Could not copy AP password: {}", e),
                };
            }
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_next_from_ap(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "setup-wifi".to_string();
            if let Some(s) = m.provision.scan_wifis() {
                m.status_msg = s;
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_scan_wifi(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            if let Some(s) = m.provision.scan_wifis() {
                m.status_msg = s;
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_back_to_ap(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "setup-ap".to_string();
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_submit_setup(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();

            let sel_idx = win.get_selected_wifi_idx();
            m.provision.selected_wifi_idx = if sel_idx >= 0 {
                Some(sel_idx as usize)
            } else {
                None
            };
            m.provision.manual_ssid = win.get_manual_ssid().to_string();
            m.provision.wifi_password = win.get_wifi_password().to_string();
            m.provision.show_password = win.get_show_password();

            let manual = m.provision.manual_ssid.trim().to_string();
            let ssid = if !manual.is_empty() {
                manual
            } else if let Some(idx) = m.provision.selected_wifi_idx {
                m.provision
                    .networks
                    .get(idx)
                    .map(|n| n.ssid.trim().to_string())
                    .unwrap_or_default()
            } else {
                String::new()
            };

            if ssid.is_empty() {
                m.status_msg = format!(
                    "Please select or enter a Wi-Fi SSID for '{}'.",
                    AP_SSID
                );
            } else {
                let pw = m.provision.wifi_password.clone();
                if let Some(s) = m.provision.submit_ap_setup(ssid, pw) {
                    m.status_msg = s;
                }
            }
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_back_to_wifi(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.current_screen = "setup-wifi".to_string();
            sync_ui_from_model(&win, &mut m, &ota);
        });
    }

    {
        let ui_w = ui.as_weak();
        let m_arc = model.clone();
        let ota_arc = ctrl_ota.clone();
        ui.on_finish_reconnect(move || {
            let Some(win) = ui_w.upgrade() else { return };
            let mut m = m_arc.lock().unwrap();
            let ota = ota_arc.lock().unwrap();
            m.layout.setup_completed = true;
            m.in_initial_setup = false;
            m.current_screen = "dashboard".to_string();
            sync_shared_state(&m);
            let _ = save_layout_config(&m.layout);
            sync_ui_from_model(&win, &mut m, &ota);
            drop(m);
            drop(ota);
            trigger_controller_search(&m_arc, true);
        });
    }
}

fn sync_preview_side_cached(
    ui: &AppWindow,
    layout: &LayoutConfig,
    side: Side,
    cache_sig: &mut String,
    cache_items: &mut Vec<CachedPreviewEntry>,
) {
    let raw_items = build_side_preview_items(layout, side);
    let entries: Vec<CachedPreviewEntry> = raw_items
        .into_iter()
        .map(|d| CachedPreviewEntry {
            strip_idx: d.strip_idx,
            visual_offset: d.visual_offset,
        })
        .collect();
    let sig: String = entries
        .iter()
        .map(|d| format!("{}:{:.3}", d.strip_idx, d.visual_offset))
        .collect::<Vec<_>>()
        .join(",");

    if *cache_sig != sig || *cache_items != entries {
        *cache_sig = sig;
        *cache_items = entries.clone();
        let slint_items: Vec<LedPreviewItem> = entries
            .into_iter()
            .map(|d| LedPreviewItem {
                strip_idx: d.strip_idx,
                visual_offset: d.visual_offset,
            })
            .collect();
        let rc = ModelRc::new(VecModel::from(slint_items));
        match side {
            Side::Top => ui.set_top_items(rc),
            Side::Bottom => ui.set_bottom_items(rc),
            Side::Left => ui.set_left_items(rc),
            Side::Right => ui.set_right_items(rc),
        }
    }
}

fn sync_ui_from_model(ui: &AppWindow, m: &mut AppModel, ota: &ControllerOtaManager) {
    let screen = m.current_screen.as_str();
    ui.set_screen(screen.into());
    ui.set_dock_active_index(dock_index_for_screen(screen));
    ui.set_in_initial_setup(m.in_initial_setup);

    ui.set_controller_connected(m.esp_connected);
    ui.set_controller_searching(m.esp_checking);
    ui.set_controller_status(
        if m.esp_connected {
            "Controller Connected"
        } else {
            "Controller Disconnected"
        }
        .into(),
    );
    ui.set_status_msg(m.status_msg.clone().into());

    let ota_updating = ota.updating;
    let ota_done = ota.stage == ControllerOtaStage::Done;
    ui.set_controller_checking(ota.stage == ControllerOtaStage::Checking);
    ui.set_controller_update_available(ota.update_available || ota_done);
    ui.set_controller_available_version(
        if ota_done {
            "Updated"
        } else if !ota.available_summary.is_empty() {
            ota.available_summary.as_str()
        } else {
            ""
        }
        .into(),
    );
    ui.set_controller_status_detail(
        format!("{} [{}]", ota.message, ota.stage_label()).into(),
    );
    ui.set_controller_updating(ota_updating);
    ui.set_controller_elapsed_secs(ota.elapsed_secs as i32);
    ui.set_controller_dl_progress(ota.dl_progress);
    ui.set_controller_flash_progress(ota.flash_progress);

    let _ = ESP32_UDP_PORT;

    let streaming_now = screen == "color"
        || screen == "calibration"
        || m.mode == ControlMode::On
        || (m.mode == ControlMode::Auto && m.auto_was_fullscreen);

    ui.set_control_state(m.mode.as_str().into());
    ui.set_is_streaming(streaming_now);
    ui.set_total_leds(m.layout.total_leds() as i32);
    ui.set_top_leds(m.layout.top as i32);
    ui.set_bottom_leds(m.layout.bottom as i32);
    ui.set_left_leds(m.layout.left as i32);
    ui.set_right_leds(m.layout.right as i32);
    ui.set_start_corner(m.layout.start_corner.short_label().into());
    let dir_str = match m.layout.direction {
        Direction::Clockwise => "clockwise",
        Direction::CounterClockwise => "counter-clockwise",
    };
    ui.set_direction(dir_str.into());
    ui.set_direction_symbol(
        if m.layout.direction == Direction::Clockwise {
            "↻"
        } else {
            "↺"
        }
        .into(),
    );

    let disp_sig: String = if m.displays.is_empty() {
        "Primary Display".to_string()
    } else {
        m.displays
            .iter()
            .map(|d| d.name.as_str())
            .collect::<Vec<_>>()
            .join("|")
    };
    if disp_sig != m.ui_cache.displays_sig {
        m.ui_cache.displays_sig = disp_sig;
        let disp_labels: Vec<slint::SharedString> = if m.displays.is_empty() {
            vec!["Primary Display".into()]
        } else {
            m.displays.iter().map(|d| d.name.clone().into()).collect()
        };
        ui.set_display_names(ModelRc::new(VecModel::from(disp_labels)));
    }
    ui.set_selected_display_idx(m.selected_display_idx as i32);

    let mut pin_opts_raw: Vec<String> = STANDARD_PINS
        .iter()
        .map(|p| format!("GPIO {}", p))
        .collect();
    for prof in &m.layout.custom_pin_profiles {
        pin_opts_raw.push(format!("{} ({} LEDs)", prof.name, prof.total_leds()));
    }
    let pins_sig = pin_opts_raw.join("|");
    if pins_sig != m.ui_cache.pins_sig {
        m.ui_cache.pins_sig = pins_sig;
        let pin_opts: Vec<slint::SharedString> =
            pin_opts_raw.into_iter().map(Into::into).collect();
        ui.set_pin_option_labels(ModelRc::new(VecModel::from(pin_opts)));
    }

    let selected_pin_idx = match &m.layout.active_pin {
        PinSelection::Standard { pin } => STANDARD_PINS
            .iter()
            .position(|&p| p == *pin)
            .unwrap_or(3) as i32,
        PinSelection::Custom { profile_id } => m
            .layout
            .custom_pin_profiles
            .iter()
            .position(|p| &p.id == profile_id)
            .map(|i| (STANDARD_PINS.len() + i) as i32)
            .unwrap_or(3),
    };
    ui.set_selected_pin_option_idx(selected_pin_idx);
    ui.set_pin_warning_msg(m.pin_warning_msg.clone().into());

    let active_idx_0 = (m.active_led.max(1) - 1) as i32;
    let active_off = m
        .layout
        .led_offsets
        .get(active_idx_0 as usize)
        .copied()
        .unwrap_or(0.0);
    ui.set_active_led(m.active_led as i32);
    ui.set_active_offset(active_off);
    ui.set_offset_text(format!("{:+.3}", active_off).into());

    let layout_snap = m.layout.clone();
    sync_preview_side_cached(
        ui,
        &layout_snap,
        Side::Top,
        &mut m.ui_cache.top_sig,
        &mut m.ui_cache.top_items,
    );
    sync_preview_side_cached(
        ui,
        &layout_snap,
        Side::Bottom,
        &mut m.ui_cache.bottom_sig,
        &mut m.ui_cache.bottom_items,
    );
    sync_preview_side_cached(
        ui,
        &layout_snap,
        Side::Left,
        &mut m.ui_cache.left_sig,
        &mut m.ui_cache.left_items,
    );
    sync_preview_side_cached(
        ui,
        &layout_snap,
        Side::Right,
        &mut m.ui_cache.right_sig,
        &mut m.ui_cache.right_items,
    );

    ui.set_brightness(m.layout.tuning.brightness.clamp(0.0, 1.5));
    ui.set_gamma(m.layout.tuning.gamma.clamp(1.0, 3.5));
    ui.set_wb_r(m.layout.tuning.wb_r.clamp(0.0, 2.0));
    ui.set_wb_g(m.layout.tuning.wb_g.clamp(0.0, 2.0));
    ui.set_wb_b(m.layout.tuning.wb_b.clamp(0.0, 2.0));

    ui.set_pm_view_mode(m.pm_view_mode.clone().into());
    ui.set_pm_form_title(
        if m.pm_view_mode == "edit" {
            "Edit Pin"
        } else {
            "Add Pin"
        }
        .into(),
    );
    ui.set_pm_draft_name(m.pm_draft_name.clone().into());
    ui.set_pm_error_msg(m.pm_error_msg.clone().into());
    ui.set_pm_info_msg(m.pm_info_msg.clone().into());

    let active_custom_id = match &m.layout.active_pin {
        PinSelection::Custom { profile_id } => Some(profile_id.as_str()),
        PinSelection::Standard { .. } => None,
    };

    let profiles_sig: String = m
        .layout
        .custom_pin_profiles
        .iter()
        .map(|p| {
            format!(
                "{}:{}:{}:{}:{}",
                p.id,
                p.name,
                p.total_leds(),
                p.summary(),
                active_custom_id == Some(p.id.as_str())
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    if profiles_sig != m.ui_cache.profiles_sig {
        m.ui_cache.profiles_sig = profiles_sig;
        let prof_items: Vec<PinProfileItem> = m
            .layout
            .custom_pin_profiles
            .iter()
            .map(|p| PinProfileItem {
                id: p.id.clone().into(),
                name: p.name.clone().into(),
                total_leds: p.total_leds() as i32,
                summary: p.summary().into(),
                in_use: active_custom_id == Some(p.id.as_str()),
            })
            .collect();
        ui.set_pm_profiles(ModelRc::new(VecModel::from(prof_items)));
    }

    let computed = compute_row_ranges(&m.pm_draft_rows);
    let previews = preview_draft_rows(
        &m.pm_draft_rows,
        &m.layout.custom_pin_profiles,
        m.pm_editing_id.as_deref(),
    );

    let draft_rows_sig: String = m
        .pm_draft_rows
        .iter()
        .enumerate()
        .map(|(i, r)| {
            let p_idx = STANDARD_PINS
                .iter()
                .position(|&p| p == r.pin)
                .unwrap_or(3) as i32;
            let comp = computed.get(i);
            let prev = previews.get(i);
            format!(
                "{}:{}:{}:{}:{}",
                p_idx,
                r.input,
                comp.map(|c| c.range_text.as_str()).unwrap_or(""),
                prev.map(|x| x.used_text.as_str()).unwrap_or(""),
                comp.map(|c| c.is_valid).unwrap_or(false)
            )
        })
        .collect::<Vec<_>>()
        .join("|");
    if draft_rows_sig != m.ui_cache.draft_rows_sig {
        m.ui_cache.draft_rows_sig = draft_rows_sig;
        let draft_row_items: Vec<PinRowItem> = m
            .pm_draft_rows
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let p_idx = STANDARD_PINS
                    .iter()
                    .position(|&p| p == r.pin)
                    .unwrap_or(3) as i32;
                let comp = computed.get(i);
                let prev = previews.get(i);
                PinRowItem {
                    pin_idx: p_idx,
                    input_text: r.input.clone().into(),
                    range_text: comp
                        .map(|c| c.range_text.clone())
                        .unwrap_or_else(|| format!("GPIO {}", r.pin))
                        .into(),
                    used_text: prev
                        .map(|x| x.used_text.clone())
                        .unwrap_or_default()
                        .into(),
                    is_valid: comp.map(|c| c.is_valid).unwrap_or(false),
                }
            })
            .collect();
        ui.set_pm_draft_rows(ModelRc::new(VecModel::from(draft_row_items)));
    }

    let wifi_sig: String = m
        .provision
        .networks
        .iter()
        .map(|w| format!("{}:{}:{}", w.ssid, w.secure, w.rssi))
        .collect::<Vec<_>>()
        .join("|");
    if wifi_sig != m.ui_cache.wifi_sig {
        m.ui_cache.wifi_sig = wifi_sig;
        let wifi_lbls: Vec<slint::SharedString> = m
            .provision
            .networks
            .iter()
            .map(|w| {
                let lock = if w.secure { "Locked" } else { "Open" };
                format!("{} — {} ({} dBm)", w.ssid, lock, w.rssi).into()
            })
            .collect();
        ui.set_wifi_labels(ModelRc::new(VecModel::from(wifi_lbls)));
    }
    ui.set_wifi_scanning(m.provision.wifi_scanning);
    ui.set_setup_submitting(m.provision.setup_submitting);
}