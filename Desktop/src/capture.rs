use crate::config::{Corner, Direction, LayoutConfig, PinSelection, TuningConfig};
use crate::pin_manager::{build_all_pins_led_udp_packet, build_led_udp_packet};
use crate::provision::resolve_esp32_addr_with_cache;
use image::imageops::FilterType;
use std::net::{SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};
use windows_capture::capture::{Context, GraphicsCaptureApiHandler};
use windows_capture::frame::Frame;
use windows_capture::graphics_capture_api::InternalCaptureControl;
use windows_capture::monitor::Monitor;
use windows_capture::settings::{
    ColorFormat, CursorCaptureSettings, DirtyRegionSettings, DrawBorderSettings,
    MinimumUpdateIntervalSettings, SecondaryWindowSettings, Settings,
};

#[cfg(windows)]
use windows::Win32::Foundation::{HWND, RECT};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    EnumDisplayMonitors, GetMonitorInfoW, MonitorFromWindow, HDC, HMONITOR, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    GetForegroundWindow, GetWindowLongPtrW, GetWindowRect, IsIconic, IsWindowVisible, GWL_EXSTYLE,
    GWL_STYLE, WS_EX_TOOLWINDOW, WS_POPUP,
};

const TARGET_FPS: u64 = 30;
const BLACK_NOISE_THRESHOLD: f32 = 8.5;

#[derive(Debug, Clone)]
#[allow(dead_code)]
pub struct DisplayInfo {
    pub index: usize,
    pub name: String,
    pub width: usize,
    pub height: usize,
}

#[derive(Debug, Clone, Copy)]
struct SamplePoint {
    nx: f32,
    ny: f32,
}

#[derive(Debug, Clone, Copy)]
struct RgbAcc {
    r: f32,
    g: f32,
    b: f32,
}

struct SharedFrameBuffer {
    width: usize,
    height: usize,
    bgra: Vec<u8>,
}

struct CaptureFlags {
    stop_flag: Arc<AtomicBool>,
    latest_frame: Arc<Mutex<Option<SharedFrameBuffer>>>,
    reusable_buf: Mutex<Vec<u8>>,
}

struct FrameHandler {
    flags: Arc<CaptureFlags>,
}

impl GraphicsCaptureApiHandler for FrameHandler {
    type Flags = Arc<CaptureFlags>;
    type Error = Box<dyn std::error::Error + Send + Sync>;

    fn new(ctx: Context<Self::Flags>) -> Result<Self, Self::Error> {
        Ok(Self { flags: ctx.flags })
    }

    fn on_frame_arrived(
        &mut self,
        frame: &mut Frame,
        capture_control: InternalCaptureControl,
    ) -> Result<(), Self::Error> {
        if self.flags.stop_flag.load(Ordering::Relaxed) {
            capture_control.stop();
            return Ok(());
        }

        let w = frame.width() as usize;
        let h = frame.height() as usize;
        if let Ok(mut buffer) = frame.buffer() {
            let raw = buffer.as_raw_buffer();
            if w > 0 && h > 0 && !raw.is_empty() {
                if let Ok(mut scratch) = self.flags.reusable_buf.try_lock() {
                    scratch.clear();
                    scratch.extend_from_slice(raw);
                    let mut swapped = SharedFrameBuffer {
                        width: w,
                        height: h,
                        bgra: Vec::new(),
                    };
                    std::mem::swap(&mut swapped.bgra, &mut *scratch);

                    if let Ok(mut guard) = self.flags.latest_frame.try_lock() {
                        if let Some(prev) = guard.take() {
                            *scratch = prev.bgra;
                        }
                        *guard = Some(swapped);
                    } else {
                        *scratch = swapped.bgra;
                    }
                }
            }
        }

        Ok(())
    }

    fn on_closed(&mut self) -> Result<(), Self::Error> {
        Ok(())
    }
}

pub fn list_connected_displays() -> Vec<DisplayInfo> {
    let Ok(monitors) = Monitor::enumerate() else {
        return vec![DisplayInfo {
            index: 0,
            name: "Display 1 (1920x1080)".to_string(),
            width: 1920,
            height: 1080,
        }];
    };

    if monitors.is_empty() {
        return vec![DisplayInfo {
            index: 0,
            name: "Display 1 (1920x1080)".to_string(),
            width: 1920,
            height: 1080,
        }];
    }

    monitors
        .into_iter()
        .enumerate()
        .map(|(idx, m)| {
            let w = m.width().unwrap_or(1920) as usize;
            let h = m.height().unwrap_or(1080) as usize;
            let label = m.name().unwrap_or_else(|_| format!("Display {}", idx + 1));
            DisplayInfo {
                index: idx,
                name: format!("{} ({}x{})", label, w, h),
                width: w,
                height: h,
            }
        })
        .collect()
}

#[cfg(windows)]
unsafe extern "system" fn collect_hmonitors_proc(
    hmon: HMONITOR,
    _hdc: HDC,
    _lprc: *mut RECT,
    lparam: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::BOOL {
    let list_ptr = lparam.0 as *mut Vec<HMONITOR>;
    if !list_ptr.is_null() {
        (*list_ptr).push(hmon);
    }
    true.into()
}

#[cfg(windows)]
pub fn is_target_display_fullscreen(display_index: usize) -> bool {
    unsafe {
        let hwnd: HWND = GetForegroundWindow();
        if hwnd.0.is_null() {
            return false;
        }
        if !IsWindowVisible(hwnd).as_bool() || IsIconic(hwnd).as_bool() {
            return false;
        }

        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32;
        if (ex_style & WS_EX_TOOLWINDOW.0) != 0 {
            return false;
        }

        let mut rect = RECT::default();
        if GetWindowRect(hwnd, &mut rect).is_err() {
            return false;
        }

        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        if hmon.is_invalid() {
            return false;
        }

        let mut hmonitors: Vec<HMONITOR> = Vec::new();
        let _ = EnumDisplayMonitors(
            None,
            None,
            Some(collect_hmonitors_proc),
            windows::Win32::Foundation::LPARAM(&mut hmonitors as *mut _ as isize),
        );
        if !hmonitors.is_empty() {
            let target_idx = display_index.min(hmonitors.len() - 1);
            if hmon != hmonitors[target_idx] {
                return false;
            }
        }

        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if !GetMonitorInfoW(hmon, &mut mi).as_bool() {
            return false;
        }

        let mon_w = (mi.rcMonitor.right - mi.rcMonitor.left).abs();
        let mon_h = (mi.rcMonitor.bottom - mi.rcMonitor.top).abs();
        let win_w = (rect.right - rect.left).abs();
        let win_h = (rect.bottom - rect.top).abs();

        if mon_w <= 0 || mon_h <= 0 {
            return false;
        }

        let covers_monitor = win_w >= mon_w - 2
            && win_h >= mon_h - 2
            && rect.left <= mi.rcMonitor.left + 2
            && rect.top <= mi.rcMonitor.top + 2;

        let style = GetWindowLongPtrW(hwnd, GWL_STYLE) as u32;
        let is_popup = (style & WS_POPUP.0) != 0;

        covers_monitor && (is_popup || (win_w == mon_w && win_h == mon_h))
    }
}

#[cfg(not(windows))]
pub fn is_target_display_fullscreen(_display_index: usize) -> bool {
    false
}

fn effective_frame_len(layout: &LayoutConfig, min_led_count: usize) -> usize {
    let max_custom_end = match &layout.active_pin {
        PinSelection::Custom { profile_id } => layout
            .custom_pin_profiles
            .iter()
            .find(|p| &p.id == profile_id)
            .and_then(|prof| prof.chunks.iter().map(|c| c.end).max())
            .unwrap_or(0),
        PinSelection::Standard { .. } => 0,
    };
    layout
        .total_leds()
        .max(min_led_count)
        .max(max_custom_end)
        .max(1)
}

fn build_perimeter_points(layout: &LayoutConfig) -> Vec<SamplePoint> {
    let mut points = Vec::new();
    let edge_inset = 0.045_f32;
    let corner_inset = 0.055_f32;

    let top = layout.top;
    let right = layout.right;
    let bottom = layout.bottom;
    let left = layout.left;

    for i in 0..top {
        let t = if top == 1 {
            0.5
        } else {
            i as f32 / (top - 1) as f32
        };
        let x = corner_inset + t * (1.0 - 2.0 * corner_inset);
        points.push(SamplePoint { nx: x, ny: edge_inset });
    }

    for i in 0..right {
        let t = if right == 1 {
            0.5
        } else {
            i as f32 / (right - 1) as f32
        };
        let y = corner_inset + t * (1.0 - 2.0 * corner_inset);
        points.push(SamplePoint {
            nx: 1.0 - edge_inset,
            ny: y,
        });
    }

    for i in 0..bottom {
        let t = if bottom == 1 {
            0.5
        } else {
            i as f32 / (bottom - 1) as f32
        };
        let x = (1.0 - corner_inset) - t * (1.0 - 2.0 * corner_inset);
        points.push(SamplePoint {
            nx: x,
            ny: 1.0 - edge_inset,
        });
    }

    for i in 0..left {
        let t = if left == 1 {
            0.5
        } else {
            i as f32 / (left - 1) as f32
        };
        let y = (1.0 - corner_inset) - t * (1.0 - 2.0 * corner_inset);
        points.push(SamplePoint {
            nx: edge_inset,
            ny: y,
        });
    }

    if points.is_empty() {
        return points;
    }

    let n = points.len();
    let start_idx = match layout.start_corner {
        Corner::TopLeft => 0,
        Corner::TopRight => top.saturating_sub(1).min(n - 1),
        Corner::BottomRight => (top + right + bottom).saturating_sub(1).min(n - 1),
        Corner::BottomLeft => (top + right + bottom).min(n - 1),
    };

    let mut ordered = Vec::with_capacity(n);
    match layout.direction {
        Direction::Clockwise => {
            for k in 0..n {
                ordered.push(points[(start_idx + k) % n]);
            }
        }
        Direction::CounterClockwise => {
            for k in 0..n {
                ordered.push(points[(start_idx + n - (k % n)) % n]);
            }
        }
    }

    ordered
}

fn sample_bgra_area(
    frame: &[u8],
    width: usize,
    height: usize,
    nx: f32,
    ny: f32,
    radius_px: usize,
) -> (f32, f32, f32) {
    if width == 0 || height == 0 || frame.len() < width * height * 4 {
        return (0.0, 0.0, 0.0);
    }

    let cx = ((nx.clamp(0.0, 1.0)) * (width.saturating_sub(1)) as f32).round() as isize;
    let cy = ((ny.clamp(0.0, 1.0)) * (height.saturating_sub(1)) as f32).round() as isize;
    let r = radius_px.max(1) as isize;

    let x0 = (cx - r).max(0) as usize;
    let x1 = (cx + r).min(width.saturating_sub(1) as isize) as usize;
    let y0 = (cy - r).max(0) as usize;
    let y1 = (cy + r).min(height.saturating_sub(1) as isize) as usize;

    let mut sum_r = 0.0_f32;
    let mut sum_g = 0.0_f32;
    let mut sum_b = 0.0_f32;
    let mut count = 0.0_f32;

    let step = if (x1 - x0) > 10 || (y1 - y0) > 10 {
        2
    } else {
        1
    };

    let mut y = y0;
    while y <= y1 {
        let row_offset = y * width * 4;
        let mut x = x0;
        while x <= x1 {
            let idx = row_offset + x * 4;
            let b = frame[idx] as f32;
            let g = frame[idx + 1] as f32;
            let r = frame[idx + 2] as f32;
            let cr = if r < BLACK_NOISE_THRESHOLD { 0.0 } else { r };
            let cg = if g < BLACK_NOISE_THRESHOLD { 0.0 } else { g };
            let cb = if b < BLACK_NOISE_THRESHOLD { 0.0 } else { b };
            sum_r += cr;
            sum_g += cg;
            sum_b += cb;
            count += 1.0;
            x += step;
        }
        y += step;
    }

    if count <= 0.0 {
        (0.0, 0.0, 0.0)
    } else {
        let avg_r = sum_r / count;
        let avg_g = sum_g / count;
        let avg_b = sum_b / count;
        let luma = 0.2126 * avg_r + 0.7152 * avg_g + 0.0722 * avg_b;
        if luma < 7.0 {
            (0.0, 0.0, 0.0)
        } else {
            (avg_r, avg_g, avg_b)
        }
    }
}

fn apply_tuning_and_gamma(r: f32, g: f32, b: f32, tuning: &TuningConfig) -> (u8, u8, u8) {
    if r <= 0.0 && g <= 0.0 && b <= 0.0 {
        return (0, 0, 0);
    }

    let brightness = tuning.brightness.clamp(0.0, 1.5);
    let gamma = tuning.gamma.clamp(1.0, 3.2);
    let wb_r = tuning.wb_r.clamp(0.2, 2.0);
    let wb_g = tuning.wb_g.clamp(0.2, 2.0);
    let wb_b = tuning.wb_b.clamp(0.2, 2.0);

    let nr = ((r / 255.0) * wb_r).clamp(0.0, 1.0);
    let ng = ((g / 255.0) * wb_g).clamp(0.0, 1.0);
    let nb = ((b / 255.0) * wb_b).clamp(0.0, 1.0);

    let gr = nr.powf(gamma) * brightness * 255.0;
    let gg = ng.powf(gamma) * brightness * 255.0;
    let gb = nb.powf(gamma) * brightness * 255.0;

    (
        gr.clamp(0.0, 255.0).round() as u8,
        gg.clamp(0.0, 255.0).round() as u8,
        gb.clamp(0.0, 255.0).round() as u8,
    )
}

fn send_led_frame(
    sock: &UdpSocket,
    target: SocketAddr,
    layout: &LayoutConfig,
    rgb_frame: &[(u8, u8, u8)],
) {
    let packet = build_led_udp_packet(&layout.active_pin, &layout.custom_pin_profiles, rgb_frame);
    let _ = sock.send_to(&packet, target);
}

fn send_all_pins_color(
    sock: &UdpSocket,
    target: SocketAddr,
    layout: &LayoutConfig,
    led_count: usize,
    px: (u8, u8, u8),
) {
    let packet = build_all_pins_led_udp_packet(&layout.custom_pin_profiles, led_count, px);
    let _ = sock.send_to(&packet, target);
}

fn resolve_effective_target(
    base_target: SocketAddr,
    cached_ip: Option<&str>,
    discovered_ip: &Arc<Mutex<Option<String>>>,
) -> SocketAddr {
    if let Ok(g) = discovered_ip.lock() {
        if let Some(ip_s) = g.as_ref() {
            if let Ok(ip) = ip_s.trim().parse::<std::net::IpAddr>() {
                return SocketAddr::new(ip, base_target.port());
            }
        }
    }
    if let Some(ip_s) = cached_ip {
        if let Ok(ip) = ip_s.trim().parse::<std::net::IpAddr>() {
            return SocketAddr::new(ip, base_target.port());
        }
    }
    base_target
}

pub fn run_ambilight_stream(
    mut target: SocketAddr,
    cached_ip: Option<String>,
    discovered_ip: Arc<Mutex<Option<String>>>,
    esp_connected: Arc<AtomicBool>,
    mut layout: LayoutConfig,
    layout_shared: Arc<Mutex<LayoutConfig>>,
    tuning_shared: Arc<Mutex<TuningConfig>>,
    stop_flag: Arc<AtomicBool>,
    alive_flag: Arc<AtomicBool>,
) -> Result<(), String> {
    layout.sync_offsets();
    let mut base_points = build_perimeter_points(&layout);
    let mut frame_len = effective_frame_len(&layout, 1);

    let monitors = Monitor::enumerate().map_err(|e| format!("Monitor::enumerate failed: {}", e))?;
    if monitors.is_empty() {
        return Err("No displays found".to_string());
    }
    let idx = if layout.display_index < monitors.len() {
        layout.display_index
    } else {
        0
    };
    let monitor = monitors
        .into_iter()
        .nth(idx)
        .ok_or_else(|| "Failed to select display".to_string())?;

    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("UDP bind failed: {}", e))?;
    let _ = sock.set_write_timeout(Some(Duration::from_millis(50)));

    let latest_frame: Arc<Mutex<Option<SharedFrameBuffer>>> = Arc::new(Mutex::new(None));
    let capture_flags = Arc::new(CaptureFlags {
        stop_flag: stop_flag.clone(),
        latest_frame: latest_frame.clone(),
        reusable_buf: Mutex::new(Vec::new()),
    });

    let settings = Settings::new(
        monitor,
        CursorCaptureSettings::Default,
        DrawBorderSettings::WithoutBorder,
        SecondaryWindowSettings::Default,
        MinimumUpdateIntervalSettings::Default,
        DirtyRegionSettings::Default,
        ColorFormat::Bgra8,
        capture_flags,
    );

    let capture_thread = thread::spawn(move || {
        let _ = FrameHandler::start(settings);
    });

    alive_flag.store(true, Ordering::SeqCst);

    let mut smoothed = vec![
        RgbAcc {
            r: 0.0,
            g: 0.0,
            b: 0.0
        };
        frame_len
    ];
    let mut rgb_frame = vec![(0_u8, 0_u8, 0_u8); frame_len];
    let mut last_frame: Option<SharedFrameBuffer> = None;

    let frame_duration = Duration::from_millis(1000 / TARGET_FPS);
    let mut last_discovery = Instant::now() - Duration::from_secs(10);

    while !stop_flag.load(Ordering::Relaxed) {
        let loop_start = Instant::now();

        if let Ok(g) = layout_shared.lock() {
            if g.top != layout.top
                || g.bottom != layout.bottom
                || g.left != layout.left
                || g.right != layout.right
                || g.start_corner != layout.start_corner
                || g.direction != layout.direction
                || g.active_pin != layout.active_pin
                || g.custom_pin_profiles != layout.custom_pin_profiles
                || g.led_offsets != layout.led_offsets
            {
                layout = g.clone();
                layout.sync_offsets();
                base_points = build_perimeter_points(&layout);
                frame_len = effective_frame_len(&layout, 1);
                smoothed.resize(
                    frame_len,
                    RgbAcc {
                        r: 0.0,
                        g: 0.0,
                        b: 0.0,
                    },
                );
                rgb_frame.resize(frame_len, (0, 0, 0));
            }
        }

        target = resolve_effective_target(target, cached_ip.as_deref(), &discovered_ip);

        if !esp_connected.load(Ordering::Relaxed) && last_discovery.elapsed() >= Duration::from_secs(2)
        {
            last_discovery = Instant::now();
            if let Some(found) = resolve_esp32_addr_with_cache(cached_ip.as_deref()) {
                target = found;
                if let Ok(mut g) = discovered_ip.lock() {
                    *g = Some(found.ip().to_string());
                }
                esp_connected.store(true, Ordering::Relaxed);
            }
        }

        let tuning = tuning_shared
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| layout.tuning.clone());

        if let Ok(mut guard) = latest_frame.try_lock() {
            if let Some(fresh) = guard.take() {
                last_frame = Some(fresh);
            }
        }

        if let Some(buf) = last_frame.as_ref() {
            let sample_radius = ((buf.width.min(buf.height) as f32) * 0.018).max(3.0) as usize;
            let pts_len = base_points.len();
            for i in 0..frame_len {
                if i < pts_len {
                    let pt = base_points[i];
                    let offset = layout.led_offsets.get(i).copied().unwrap_or(0.0);
                    let is_horizontal = pt.ny <= 0.12 || pt.ny >= 0.88;
                    let (sx, sy) = if is_horizontal {
                        ((pt.nx + offset).clamp(0.02, 0.98), pt.ny)
                    } else {
                        (pt.nx, (pt.ny + offset).clamp(0.02, 0.98))
                    };

                    let (raw_r, raw_g, raw_b) =
                        sample_bgra_area(&buf.bgra, buf.width, buf.height, sx, sy, sample_radius);

                    let alpha = 0.45_f32;
                    smoothed[i].r = smoothed[i].r + alpha * (raw_r - smoothed[i].r);
                    smoothed[i].g = smoothed[i].g + alpha * (raw_g - smoothed[i].g);
                    smoothed[i].b = smoothed[i].b + alpha * (raw_b - smoothed[i].b);

                    rgb_frame[i] = apply_tuning_and_gamma(
                        smoothed[i].r,
                        smoothed[i].g,
                        smoothed[i].b,
                        &tuning,
                    );
                } else {
                    rgb_frame[i] = (0, 0, 0);
                }
            }
            send_led_frame(&sock, target, &layout, &rgb_frame);
        }

        let elapsed = loop_start.elapsed();
        if elapsed < frame_duration {
            thread::sleep(frame_duration - elapsed);
        }
    }

    stop_flag.store(true, Ordering::SeqCst);
    let _ = capture_thread.join();

    let off_frame = vec![(0_u8, 0_u8, 0_u8); frame_len];
    send_led_frame(&sock, target, &layout, &off_frame);

    alive_flag.store(false, Ordering::SeqCst);
    Ok(())
}

pub fn run_calibration_single_led_stream(
    target: SocketAddr,
    cached_ip: Option<String>,
    discovered_ip: Arc<Mutex<Option<String>>>,
    _esp_connected: Arc<AtomicBool>,
    led_count: usize,
    layout_shared: Arc<Mutex<LayoutConfig>>,
    active_led_idx: Arc<AtomicUsize>,
    stop_flag: Arc<AtomicBool>,
) -> Result<(), String> {
    if led_count == 0 {
        return Ok(());
    }
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("UDP bind failed: {}", e))?;
    let _ = sock.set_write_timeout(Some(Duration::from_millis(50)));

    while !stop_flag.load(Ordering::Relaxed) {
        let cur_target = resolve_effective_target(target, cached_ip.as_deref(), &discovered_ip);
        let cur_layout = layout_shared.lock().map(|g| g.clone()).unwrap_or_default();
        let total = effective_frame_len(&cur_layout, led_count);
        let active = active_led_idx.load(Ordering::Relaxed) % total;
        let mut rgb_frame = vec![(0_u8, 0_u8, 0_u8); total];
        rgb_frame[active] = (255, 255, 255);
        send_led_frame(&sock, cur_target, &cur_layout, &rgb_frame);
        thread::sleep(Duration::from_millis(45));
    }

    let final_target = resolve_effective_target(target, cached_ip.as_deref(), &discovered_ip);
    let final_layout = layout_shared.lock().map(|g| g.clone()).unwrap_or_default();
    let total = effective_frame_len(&final_layout, led_count);
    let off_frame = vec![(0_u8, 0_u8, 0_u8); total];
    send_led_frame(&sock, final_target, &final_layout, &off_frame);
    Ok(())
}

pub fn run_white_calibration_stream(
    target: SocketAddr,
    cached_ip: Option<String>,
    discovered_ip: Arc<Mutex<Option<String>>>,
    _esp_connected: Arc<AtomicBool>,
    led_count: usize,
    layout_shared: Arc<Mutex<LayoutConfig>>,
    tuning_shared: Arc<Mutex<TuningConfig>>,
    stop_flag: Arc<AtomicBool>,
) -> Result<(), String> {
    if led_count == 0 {
        return Ok(());
    }
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| format!("UDP bind failed: {}", e))?;
    let _ = sock.set_write_timeout(Some(Duration::from_millis(50)));

    while !stop_flag.load(Ordering::Relaxed) {
        let cur_target = resolve_effective_target(target, cached_ip.as_deref(), &discovered_ip);
        let cur_layout = layout_shared.lock().map(|g| g.clone()).unwrap_or_default();
        let tuning = tuning_shared
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| cur_layout.tuning.clone());

        let px = apply_tuning_and_gamma(255.0, 255.0, 255.0, &tuning);
        let total = effective_frame_len(&cur_layout, led_count);
        send_all_pins_color(&sock, cur_target, &cur_layout, total, px);
        thread::sleep(Duration::from_millis(50));
    }

    let final_target = resolve_effective_target(target, cached_ip.as_deref(), &discovered_ip);
    let final_layout = layout_shared.lock().map(|g| g.clone()).unwrap_or_default();
    let total = effective_frame_len(&final_layout, led_count);
    send_all_pins_color(&sock, final_target, &final_layout, total, (0, 0, 0));
    Ok(())
}

#[allow(dead_code)]
pub fn generate_calibration_preview_png(
    layout: &LayoutConfig,
    active_led_idx: usize,
) -> Result<Vec<u8>, String> {
    let w: u32 = 320;
    let h: u32 = 180;
    let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([15, 23, 42, 255]));

    let points = build_perimeter_points(layout);
    for (i, pt) in points.iter().enumerate() {
        let px = ((pt.nx.clamp(0.0, 1.0)) * (w - 1) as f32).round() as i32;
        let py = ((pt.ny.clamp(0.0, 1.0)) * (h - 1) as f32).round() as i32;
        let is_active = i == active_led_idx;
        let color = if is_active {
            image::Rgba([250, 204, 21, 255])
        } else {
            image::Rgba([56, 189, 248, 255])
        };
        let rad = if is_active { 5 } else { 3 };
        for dy in -rad..=rad {
            for dx in -rad..=rad {
                let xx = px + dx;
                let yy = py + dy;
                if xx >= 0 && yy >= 0 && (xx as u32) < w && (yy as u32) < h {
                    img.put_pixel(xx as u32, yy as u32, color);
                }
            }
        }
    }

    let resized = image::imageops::resize(&img, w, h, FilterType::Nearest);
    let mut out = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut out);
    resized
        .write_to(&mut cursor, image::ImageFormat::Png)
        .map_err(|e| format!("PNG encode failed: {}", e))?;
    Ok(out)
}
