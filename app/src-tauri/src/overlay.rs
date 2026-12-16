//! Click-through window that shows where the agent is acting. It covers one display and follows the action.
use freefall_core::Rect;
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize};

#[derive(Clone, Serialize)]
struct Mark<'a> { kind: &'a str, x: f64, y: f64, w: f64, h: f64, label: &'a str }

/// `rect` is in the OS input space: points on macOS, physical pixels on Windows and Linux.
pub fn mark(app: &AppHandle, kind: &str, rect: Rect, label: &str) {
    let Some(win) = app.get_webview_window("overlay") else { return };
    let (cx, cy) = rect.center();
    for m in app.available_monitors().unwrap_or_default() {
        let css = m.scale_factor();
        let input = if cfg!(target_os = "macos") { css } else { 1.0 };
        let (x, y) = (m.position().x as f64 / input, m.position().y as f64 / input);
        let (w, h) = (m.size().width as f64 / input, m.size().height as f64 / input);
        if cx < x || cy < y || cx >= x + w || cy >= y + h {
            continue;
        }
        place(&win, *m.position(), *m.size());
        let k = input / css;
        let _ = app.emit_to("overlay", "mark", Mark { kind, x: (rect.x - x) * k, y: (rect.y - y) * k, w: rect.w * k, h: rect.h * k, label });
        return;
    }
}

pub fn clear(app: &AppHandle) {
    let _ = app.emit_to("overlay", "clear", ());
}

pub fn init(app: &AppHandle) {
    let Some(win) = app.get_webview_window("overlay") else { return };
    let _ = win.set_ignore_cursor_events(true);
    if let Ok(Some(m)) = app.primary_monitor() {
        place(&win, *m.position(), *m.size());
    }
}

fn place(win: &tauri::WebviewWindow, pos: PhysicalPosition<i32>, size: PhysicalSize<u32>) {
    if win.outer_position().ok() != Some(pos) {
        let _ = win.set_position(pos);
    }
    if win.outer_size().ok() != Some(size) {
        let _ = win.set_size(size);
    }
}
