use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::Arc;
use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

#[cfg(windows)]
use windows::core::w;
#[cfg(windows)]
use windows::Win32::Foundation::{
    CloseHandle, GetLastError, HANDLE, HGLOBAL, HWND, LPARAM, LRESULT, WPARAM,
};
#[cfg(windows)]
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromWindow, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
#[cfg(windows)]
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
};
#[cfg(windows)]
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, FindWindowW, GetSystemMetrics, GetWindowLongPtrW, GetWindowRect, IsWindow,
    IsWindowVisible, PostMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, ShowWindow,
    GWLP_WNDPROC, GWL_EXSTYLE, GWL_STYLE, HWND_TOP, SC_MINIMIZE, SM_CXSCREEN, SM_CYSCREEN,
    SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOZORDER, SW_HIDE, SW_RESTORE, SW_SHOW, WM_CLOSE,
    WM_SYSCOMMAND, WS_CAPTION, WS_EX_DLGMODALFRAME, WS_EX_TOOLWINDOW, WS_EX_WINDOWEDGE,
    WS_MAXIMIZEBOX, WS_MINIMIZEBOX, WS_SYSMENU, WS_THICKFRAME,
};

#[cfg(windows)]
static ORIG_WNDPROC: AtomicIsize = AtomicIsize::new(0);

#[cfg(windows)]
unsafe extern "system" fn tray_minimize_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_SYSCOMMAND && ((wparam.0 as u32) & 0xFFF0) == SC_MINIMIZE {
        let _ = ShowWindow(hwnd, SW_HIDE);
        return LRESULT(0);
    }
    let orig = ORIG_WNDPROC.load(Ordering::Acquire);
    if orig != 0 {
        let proc_fn: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT =
            std::mem::transmute(orig as *const ());
        return CallWindowProcW(Some(proc_fn), hwnd, msg, wparam, lparam);
    }
    LRESULT(0)
}

#[cfg(windows)]
fn install_minimize_to_tray_hook(hwnd: HWND) {
    if ORIG_WNDPROC.load(Ordering::Acquire) == 0 {
        unsafe {
            let prev = SetWindowLongPtrW(
                hwnd,
                GWLP_WNDPROC,
                tray_minimize_wndproc as *const () as isize,
            );
            if prev != 0 {
                let _ = ORIG_WNDPROC.compare_exchange(
                    0,
                    prev,
                    Ordering::AcqRel,
                    Ordering::Acquire,
                );
            }
        }
    }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
struct SavedWindowStyle {
    hwnd: isize,
    style: isize,
    ex_style: isize,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

pub struct WindowTrayController {
    tray_icon: Option<TrayIcon>,
    #[cfg(windows)]
    saved_style: Option<SavedWindowStyle>,
    #[cfg(windows)]
    fullscreen_active: bool,
    #[cfg(windows)]
    hidden_to_tray: bool,
}

impl WindowTrayController {
    pub fn new(pending_restore: Arc<AtomicBool>, pending_exit: Arc<AtomicBool>) -> Self {
        let mut ctl = Self {
            tray_icon: None,
            #[cfg(windows)]
            saved_style: None,
            #[cfg(windows)]
            fullscreen_active: false,
            #[cfg(windows)]
            hidden_to_tray: false,
        };
        ctl.init_tray(pending_restore, pending_exit);
        ctl
    }

    fn init_tray(&mut self, _pending_restore: Arc<AtomicBool>, _pending_exit: Arc<AtomicBool>) {
        if let Ok(icon) = load_tray_icon() {
            if let Ok(ti) = TrayIconBuilder::new()
                .with_tooltip("Aura Pro")
                .with_icon(icon)
                .build()
            {
                self.tray_icon = Some(ti);
            }
        }
    }

    #[cfg(windows)]
    #[allow(dead_code)]
    pub fn hide_to_tray(&mut self) {
        if let Some(hwnd) = find_app_hwnd() {
            install_minimize_to_tray_hook(hwnd);
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
                self.hidden_to_tray = true;
            }
        }
    }

    #[cfg(windows)]
    pub fn restore_from_tray(&mut self) {
        if let Some(hwnd) = find_app_hwnd() {
            install_minimize_to_tray_hook(hwnd);
            unsafe {
                if !IsWindowVisible(hwnd).as_bool() {
                    let _ = ShowWindow(hwnd, SW_SHOW);
                }
                let _ = ShowWindow(hwnd, SW_RESTORE);
                let _ = SetForegroundWindow(hwnd);
                self.hidden_to_tray = false;
            }
        }
    }

    #[cfg(not(windows))]
    pub fn restore_from_tray(&mut self) {}

    pub fn sync_fullscreen(&mut self, want_fs: bool) {
        #[cfg(windows)]
        {
            let Some(hwnd) = find_app_hwnd() else { return };
            install_minimize_to_tray_hook(hwnd);

            unsafe {
                if want_fs && !self.fullscreen_active {
                    let mut rect = std::mem::zeroed();
                    if GetWindowRect(hwnd, &mut rect).is_ok() {
                        let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                        let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                        self.saved_style = Some(SavedWindowStyle {
                            hwnd: hwnd.0 as isize,
                            style,
                            ex_style,
                            x: rect.left,
                            y: rect.top,
                            w: (rect.right - rect.left).max(1),
                            h: (rect.bottom - rect.top).max(1),
                        });

                        let new_style = style
                            & !((WS_CAPTION.0
                                | WS_THICKFRAME.0
                                | WS_MINIMIZEBOX.0
                                | WS_MAXIMIZEBOX.0
                                | WS_SYSMENU.0) as isize);
                        let new_ex = ex_style
                            & !((WS_EX_DLGMODALFRAME.0
                                | WS_EX_WINDOWEDGE.0
                                | WS_EX_TOOLWINDOW.0) as isize);

                        let _ = SetWindowLongPtrW(hwnd, GWL_STYLE, new_style);
                        let _ = SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new_ex);

                        let hmon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                        let mut mi = MONITORINFO {
                            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
                            ..Default::default()
                        };
                        let (fx, fy, fw, fh) = if GetMonitorInfoW(hmon, &mut mi).as_bool() {
                            let r = mi.rcMonitor;
                            (
                                r.left,
                                r.top,
                                (r.right - r.left).max(1),
                                (r.bottom - r.top).max(1),
                            )
                        } else {
                            (
                                0,
                                0,
                                GetSystemMetrics(SM_CXSCREEN).max(1),
                                GetSystemMetrics(SM_CYSCREEN).max(1),
                            )
                        };

                        let _ = SetWindowPos(
                            hwnd,
                            HWND_TOP,
                            fx,
                            fy,
                            fw,
                            fh,
                            SWP_FRAMECHANGED | SWP_NOACTIVATE,
                        );
                        self.fullscreen_active = true;
                    }
                } else if !want_fs && self.fullscreen_active {
                    if let Some(saved) = self.saved_style.take() {
                        let restore_hwnd = HWND(saved.hwnd as *mut _);
                        if IsWindow(restore_hwnd).as_bool() {
                            let _ = SetWindowLongPtrW(restore_hwnd, GWL_STYLE, saved.style);
                            let _ = SetWindowLongPtrW(restore_hwnd, GWL_EXSTYLE, saved.ex_style);
                            let _ = SetWindowPos(
                                restore_hwnd,
                                HWND_TOP,
                                saved.x,
                                saved.y,
                                saved.w,
                                saved.h,
                                SWP_FRAMECHANGED | SWP_NOZORDER | SWP_NOACTIVATE,
                            );
                        }
                    }
                    self.fullscreen_active = false;
                }
            }
        }
        #[cfg(not(windows))]
        {
            let _ = want_fs;
        }
    }

    pub fn handle_tray_events<F: FnMut()>(
        &mut self,
        pending_restore: &Arc<AtomicBool>,
        pending_exit: &Arc<AtomicBool>,
        mut on_before_exit: F,
    ) {
        #[cfg(windows)]
        if let Some(hwnd) = find_app_hwnd() {
            install_minimize_to_tray_hook(hwnd);
        }

        while let Ok(ev) = TrayIconEvent::receiver().try_recv() {
            match ev {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                }
                | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                } => {
                    pending_restore.store(true, Ordering::SeqCst);
                }
                _ => {}
            }
        }

        #[cfg(windows)]
        if pending_restore.swap(false, Ordering::SeqCst) {
            self.restore_from_tray();
        }

        if pending_exit.swap(false, Ordering::SeqCst) {
            on_before_exit();
            self.tray_icon.take();
            #[cfg(windows)]
            if let Some(hwnd) = find_app_hwnd() {
                unsafe {
                    let _ = PostMessageW(hwnd, WM_CLOSE, WPARAM(0), LPARAM(0));
                }
            }
            std::process::exit(0);
        }
    }
}

#[cfg(windows)]
fn find_app_hwnd() -> Option<HWND> {
    unsafe {
        let hwnd = FindWindowW(None, w!("Aura Pro")).ok()?;
        if hwnd.0.is_null() {
            None
        } else {
            Some(hwnd)
        }
    }
}

fn load_tray_icon() -> Result<tray_icon::Icon, String> {
    let icon_bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(icon_bytes)
        .map_err(|e| format!("Failed to decode icon.png: {}", e))?
        .into_rgba8();
    let (w, h) = img.dimensions();
    tray_icon::Icon::from_rgba(img.into_raw(), w, h)
        .map_err(|e| format!("Failed to build tray icon: {}", e))
}

#[cfg(windows)]
pub fn copy_text_to_windows_clipboard(text: &str) -> Result<(), String> {
    unsafe {
        OpenClipboard(None).map_err(|_| format!("OpenClipboard failed: {:?}", GetLastError()))?;
        let _ = EmptyClipboard();

        let mut wide: Vec<u16> = text.encode_utf16().collect();
        wide.push(0);
        let byte_len = wide.len() * std::mem::size_of::<u16>();

        let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, byte_len)
            .map_err(|_| format!("GlobalAlloc failed: {:?}", GetLastError()))?;
        let ptr = GlobalLock(hmem);
        if ptr.is_null() {
            let _ = CloseClipboard();
            return Err("GlobalLock returned null".to_string());
        }
        std::ptr::copy_nonoverlapping(wide.as_ptr() as *const u8, ptr as *mut u8, byte_len);
        let _ = GlobalUnlock(hmem);

        let handle = HANDLE(hmem.0);
        let res = SetClipboardData(13u32, handle);
        let _ = CloseClipboard();
        let _ = CloseHandle(HANDLE::default());

        res.map_err(|e| format!("SetClipboardData failed: {}", e))?;
        Ok(())
    }
}

#[cfg(not(windows))]
pub fn copy_text_to_windows_clipboard(_text: &str) -> Result<(), String> {
    Ok(())
}
