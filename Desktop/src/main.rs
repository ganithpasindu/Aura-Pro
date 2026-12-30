#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app_controller;
mod capture;
mod config;
mod pin_manager;
mod provision;
mod update_app;
mod update_controller;
mod window_tray;

#[cfg(windows)]
struct SingleInstanceGuard(windows::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for SingleInstanceGuard {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(windows)]
fn acquire_single_instance() -> Option<SingleInstanceGuard> {
    use windows::core::w;
    use windows::Win32::Foundation::{GetLastError, ERROR_ALREADY_EXISTS};
    use windows::Win32::System::Threading::CreateMutexW;

    unsafe {
        let handle =
            CreateMutexW(None, true, w!("Global\\AuraProAmbilightSingleInstanceMutex")).ok()?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            let _ = windows::Win32::Foundation::CloseHandle(handle);
            return None;
        }
        Some(SingleInstanceGuard(handle))
    }
}

#[cfg(not(windows))]
fn acquire_single_instance() -> Option<()> {
    Some(())
}

fn main() -> Result<(), slint::PlatformError> {
    let _instance_guard = match acquire_single_instance() {
        Some(g) => g,
        None => return Ok(()),
    };
    app_controller::run_slint_app()
}
