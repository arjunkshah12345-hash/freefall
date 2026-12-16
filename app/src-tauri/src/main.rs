#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod action_log;
mod app;
mod focus;
mod overlay;
mod secrets;
mod settings;

fn main() {
    // WebKitGTK's DMA-BUF renderer leaves windows blank on many VMs and NVIDIA drivers.
    #[cfg(target_os = "linux")]
    if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
        std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1");
    }
    app::run();
}
