use std::path::Path;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.png");
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=ui/main_window.slint");
    println!("cargo:rerun-if-changed=ui/dashboard.slint");
    println!("cargo:rerun-if-changed=ui/led_setup.slint");
    println!("cargo:rerun-if-changed=ui/calibration.slint");
    println!("cargo:rerun-if-changed=ui/white_tuning.slint");
    println!("cargo:rerun-if-changed=ui/settings.slint");
    println!("cargo:rerun-if-changed=ui/setup_wizard.slint");
    println!("cargo:rerun-if-changed=ui/whats_new.slint");
    println!("cargo:rerun-if-changed=ui/pin_manager.slint");

    slint_build::compile("ui/main_window.slint").unwrap();

    #[cfg(windows)]
    {
        if Path::new("assets/icon.ico").exists() {
            let mut res = winres::WindowsResource::new();
            res.set_icon("assets/icon.ico");
            if let Err(e) = res.compile() {
                println!("cargo:warning=Failed to compile Windows icon resource: {}", e);
            }
        } else {
            println!("cargo:warning=assets/icon.ico not found; skipping Windows exe icon.");
        }
    }
}
