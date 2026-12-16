//! Using the pill makes Freefall the frontmost app, so the agent would end up controlling itself.
//! Remember the last other app and hand focus back before acting.
use std::time::Duration;
use tauri::AppHandle;

#[cfg(target_os = "macos")]
mod os {
    use objc2::{msg_send, sel, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSApplicationActivationOptions, NSRunningApplication, NSWorkspace};
    use objc2_foundation::NSObjectProtocol;

    pub fn front() -> Option<isize> {
        let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
        Some(app.processIdentifier() as isize)
    }
    pub fn is_self(id: isize) -> bool { id == std::process::id() as isize }
    pub fn activate(id: isize) {
        let (Some(app), Some(mtm)) = (NSRunningApplication::runningApplicationWithProcessIdentifier(id as i32), MainThreadMarker::new()) else { return };
        let me = NSApplication::sharedApplication(mtm);
        // macOS 14+ ignores activation requests unless the active app yields first.
        if me.respondsToSelector(sel!(yieldActivationToApplication:)) {
            let _: () = unsafe { msg_send![&*me, yieldActivationToApplication: &*app] };
        }
        app.activateWithOptions(NSApplicationActivationOptions::empty());
    }
}

#[cfg(target_os = "windows")]
mod os {
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId, IsWindow, SetForegroundWindow};
    pub fn front() -> Option<isize> {
        let h = unsafe { GetForegroundWindow() } as isize;
        (h != 0).then_some(h)
    }
    pub fn is_self(id: isize) -> bool {
        let mut pid = 0u32;
        unsafe { GetWindowThreadProcessId(id as _, &mut pid) };
        pid == std::process::id()
    }
    pub fn activate(id: isize) {
        unsafe {
            if IsWindow(id as _) != 0 {
                SetForegroundWindow(id as _);
            }
        }
    }
}

#[cfg(not(target_os = "linux"))]
static LAST: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

pub fn watch() {
    #[cfg(not(target_os = "linux"))]
    std::thread::spawn(|| loop {
        if let Some(id) = os::front().filter(|id| !os::is_self(*id)) {
            LAST.store(id, std::sync::atomic::Ordering::Relaxed);
        }
        std::thread::sleep(Duration::from_millis(150));
    });
}

/// Does nothing unless Freefall is in front, so voice commands never pay for it.
#[cfg(not(target_os = "linux"))]
pub async fn give_back(app: &AppHandle) {
    let last = LAST.load(std::sync::atomic::Ordering::Relaxed);
    if last == 0 || !os::front().is_some_and(os::is_self) {
        return;
    }
    let _ = app.run_on_main_thread(move || os::activate(last));
    for _ in 0..15 {
        tokio::time::sleep(Duration::from_millis(20)).await;
        if !os::front().is_some_and(os::is_self) {
            return;
        }
    }
}

/// No portable "activate that window" here; unmapping makes the window manager refocus the previous one.
#[cfg(target_os = "linux")]
pub async fn give_back(app: &AppHandle) {
    use tauri::Manager;
    let Some(pill) = app.get_webview_window("pill") else { return };
    if !pill.is_focused().unwrap_or(false) {
        return;
    }
    let _ = pill.hide();
    tokio::time::sleep(Duration::from_millis(80)).await;
    let _ = pill.set_focusable(false);
    let _ = pill.show();
    tokio::time::sleep(Duration::from_millis(60)).await;
    let _ = pill.set_focusable(true);
}
