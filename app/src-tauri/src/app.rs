use crate::{action_log::{ActionLog, LogEntry}, focus, overlay, secrets, settings::{self, Settings}};
use freefall_core::{Agent, Command, Desktop, Event, Permissions, Speed};
use freefall_voice::{Listener, VoiceEvent};
use parking_lot::Mutex;
use serde_json::json;
use std::sync::Arc;
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, LogicalSize, Manager, PhysicalPosition, State, WindowEvent,
};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};
use tokio::sync::mpsc::UnboundedSender;

const PILL_W: f64 = 480.0;
const VOICE_MODEL: &str = "base.en";

type Res<T = ()> = Result<T, String>;
fn s(e: impl std::fmt::Display) -> String { format!("{e:#}") }

#[derive(Default)]
struct App {
    settings: Mutex<Settings>,
    desktop: Mutex<Option<Arc<dyn Desktop>>>,
    agent: Mutex<Option<UnboundedSender<Command>>>,
    voice: Mutex<Option<Listener>>,
    /// Approval the user can also answer by voice.
    pending: Mutex<Option<u64>>,
    log: ActionLog,
}

// ---------- agent ----------

fn agent(app: &AppHandle) -> anyhow::Result<UnboundedSender<Command>> {
    let st = app.state::<App>();
    let mut slot = st.agent.lock();
    if let Some(tx) = slot.as_ref().filter(|tx| !tx.is_closed()) {
        return Ok(tx.clone());
    }
    let cfg = st.settings.lock().config()?;
    let desktop = {
        let mut d = st.desktop.lock();
        if d.is_none() {
            *d = Some(freefall_desktop::native().map_err(|e| anyhow::anyhow!("Freefall can't control this computer yet. Check permissions in Settings. ({e:#})"))?);
        }
        d.clone().unwrap()
    };
    let (tx, mut rx) = {
        let _rt = tauri::async_runtime::handle().inner().enter();
        Agent::spawn(desktop, cfg)
    };
    *slot = Some(tx.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while let Some(ev) = rx.recv().await {
            on_event(&app, &ev);
        }
    });
    Ok(tx)
}

fn on_event(app: &AppHandle, ev: &Event) {
    let st = app.state::<App>();
    let mut speak = None;
    match ev {
        Event::Action { label, rect, .. } => {
            st.log.push("action", label);
            if let Some(r) = rect {
                overlay::mark(app, "act", *r, label);
            }
        }
        Event::Point { rect, label } => overlay::mark(app, "point", *rect, label),
        Event::Say { text } => speak = Some(text),
        Event::Ask { question } => speak = Some(question),
        Event::Approval { id, reason, .. } => {
            *st.pending.lock() = Some(*id);
            st.log.push("approval", reason);
            speak = Some(reason);
            // The user must see this, even if they hid the pill.
            if let Some(p) = app.get_webview_window("pill").filter(|p| !p.is_visible().unwrap_or(true)) {
                let _ = p.show();
            }
        }
        Event::Done { summary } => { st.log.push("done", summary); speak = Some(summary); }
        Event::Stopped { reason } => st.log.push("stopped", reason),
        Event::Error { message } => st.log.push("error", message),
        _ => {}
    }
    if matches!(ev, Event::Done { .. } | Event::Stopped { .. } | Event::Error { .. }) {
        *st.pending.lock() = None;
        overlay::clear(app);
    }
    if let Some(text) = speak.filter(|_| st.settings.lock().spoken_replies).cloned() {
        std::thread::spawn(move || freefall_voice::speak(&text));
    }
    let _ = app.emit_to("pill", "agent", ev);
}

async fn submit(app: &AppHandle, text: String) -> Res {
    let text = text.trim().to_string();
    if text.is_empty() {
        return Ok(());
    }
    let tx = agent(app).map_err(s)?;
    app.state::<App>().log.push("you", &text);
    focus::give_back(app).await;
    tx.send(Command::Say { text }).map_err(s)
}

fn send(app: &AppHandle, cmd: Command) {
    if let Some(tx) = app.state::<App>().agent.lock().as_ref() {
        let _ = tx.send(cmd);
    }
}

async fn answer(app: &AppHandle, id: u64, allow: bool) {
    {
        let st = app.state::<App>();
        let mut p = st.pending.lock();
        if *p != Some(id) {
            return;
        }
        *p = None;
        st.log.push("you", if allow { "allowed" } else { "didn't allow" });
    }
    focus::give_back(app).await;
    send(app, Command::Approve { id, allow });
}

fn drop_agent(app: &AppHandle) {
    send(app, Command::Stop);
    *app.state::<App>().agent.lock() = None;
}

// ---------- voice ----------

fn plain(text: &str) -> String {
    text.to_lowercase().chars().filter(|c| c.is_alphanumeric() || *c == ' ').collect::<String>().trim().to_string()
}

fn on_voice(app: &AppHandle, ev: VoiceEvent) {
    match ev {
        VoiceEvent::Level(l) => { let _ = app.emit_to("pill", "voice", json!({ "type": "level", "value": l })); }
        VoiceEvent::Error(e) => { let _ = app.emit_to("pill", "voice", json!({ "type": "error", "text": e })); }
        VoiceEvent::Partial(text) => {
            let _ = app.emit_to("pill", "voice", json!({ "type": "partial", "text": text }));
            if matches!(plain(&text).as_str(), "stop" | "stop it" | "stop stop") {
                send(app, Command::Stop);
            } else if app.state::<App>().pending.lock().is_none() {
                send(app, Command::Partial { text });
            }
        }
        VoiceEvent::Final(text) => {
            let _ = app.emit_to("pill", "voice", json!({ "type": "final", "text": text }));
            let word = plain(&text);
            if matches!(word.as_str(), "stop" | "stop it" | "stop stop" | "cancel") {
                return send(app, Command::Stop);
            }
            let pending = *app.state::<App>().pending.lock();
            let app = app.clone();
            tauri::async_runtime::spawn(async move {
                let verdict = match word.as_str() {
                    "allow" | "yes allow" | "allow it" => Some(true),
                    "no" | "dont allow" | "do not allow" | "deny" => Some(false),
                    _ => None,
                };
                if let (Some(id), Some(allow)) = (pending, verdict) {
                    return answer(&app, id, allow).await;
                }
                if let Err(e) = submit(&app, text).await {
                    let _ = app.emit_to("pill", "agent", Event::Error { message: e });
                }
            });
        }
    }
}

fn voice_file() -> anyhow::Result<std::path::PathBuf> {
    Ok(settings::dir("models")?.join(format!("ggml-{VOICE_MODEL}.bin")))
}

/// Dropping the listener releases the microphone, so the OS indicator goes off too.
#[tauri::command]
async fn set_mic(app: AppHandle, on: bool) -> Res<bool> {
    tauri::async_runtime::spawn_blocking(move || {
        let st = app.state::<App>();
        let mut slot = st.voice.lock();
        if !on {
            *slot = None;
        } else if slot.is_none() {
            let file = voice_file().map_err(s)?;
            if !file.exists() {
                return Err("Download the speech model in Settings to use your voice.".into());
            }
            let handle = app.clone();
            *slot = Some(Listener::start(file, move |ev| on_voice(&handle, ev)).map_err(s)?);
        }
        Ok(slot.is_some())
    }).await.map_err(s)?
}

#[tauri::command(async)]
fn voice_ready() -> bool { voice_file().is_ok_and(|f| f.exists()) }

#[tauri::command]
async fn download_voice(app: AppHandle) -> Res {
    tauri::async_runtime::spawn_blocking(move || {
        let mut last = 101;
        freefall_voice::ensure_model(VOICE_MODEL, &settings::dir("models").map_err(s)?, |done, total| {
            let pct = if total > 0 { done * 100 / total } else { 0 };
            if pct != last {
                last = pct;
                let _ = app.emit_to("settings", "voice-download", pct);
            }
        }).map(|_| ()).map_err(s)
    }).await.map_err(s)?
}

// ---------- commands ----------
// `(async)` keeps slow OS calls off the UI thread. UI Automation also refuses to start on it on Windows.

#[tauri::command]
async fn say(app: AppHandle, text: String) -> Res { submit(&app, text).await }
#[tauri::command]
async fn approve(app: AppHandle, id: u64, allow: bool) { answer(&app, id, allow).await }
#[tauri::command]
fn stop(app: AppHandle) { send(&app, Command::Stop) }
#[tauri::command]
fn reset(app: AppHandle) { send(&app, Command::Stop); send(&app, Command::Reset); overlay::clear(&app) }

#[tauri::command]
fn set_speed(app: AppHandle, st: State<App>, speed: Speed) -> Res {
    send(&app, Command::SetSpeed { speed });
    let mut cfg = st.settings.lock();
    cfg.speed = speed;
    cfg.save().map_err(s)
}

#[tauri::command]
fn get_settings(st: State<App>) -> Settings { st.settings.lock().clone() }

#[tauri::command(async)]
fn save_settings(app: AppHandle, st: State<App>, settings: Settings) -> Res {
    let old = st.settings.lock().clone();
    if old.hotkey != settings.hotkey {
        if let Err(e) = bind_hotkey(&app, &settings.hotkey) {
            let _ = bind_hotkey(&app, &old.hotkey);
            return Err(format!("That shortcut can't be used: {e}"));
        }
    }
    settings.save().map_err(s)?;
    let rebuild = (&old.preset, &old.base_url, &old.model, old.confirm_all) != (&settings.preset, &settings.base_url, &settings.model, settings.confirm_all);
    let speed = settings.speed;
    *st.settings.lock() = settings.clone();
    if rebuild { drop_agent(&app) } else { send(&app, Command::SetSpeed { speed }) }
    let _ = app.emit_to("pill", "settings", settings);
    Ok(())
}

#[tauri::command(async)]
fn has_key(preset: String) -> bool { secrets::has_api_key(&preset) }

#[tauri::command(async)]
fn set_key(app: AppHandle, preset: String, key: String) -> Res {
    drop_agent(&app);
    if key.trim().is_empty() { secrets::clear_api_key(&preset) } else { secrets::set_api_key(&preset, key.trim()) }.map_err(s)
}

#[tauri::command]
async fn list_models(st: State<'_, App>) -> Res<Vec<String>> {
    let cfg = st.settings.lock().config_any_model().map_err(s)?;
    freefall_core::list_models(&cfg).await.map_err(s)
}

#[tauri::command]
async fn test_model(st: State<'_, App>) -> Res<u64> {
    let cfg = st.settings.lock().config().map_err(s)?;
    let t = std::time::Instant::now();
    freefall_core::test(&cfg).await.map_err(s)?;
    Ok(t.elapsed().as_millis() as u64)
}

#[tauri::command(async)]
fn permissions() -> Permissions { freefall_desktop::permissions() }
#[tauri::command(async)]
fn request_permissions() { freefall_desktop::request_permissions() }
#[tauri::command]
fn get_log(st: State<App>) -> Vec<LogEntry> { st.log.list() }
#[tauri::command]
fn clear_log(st: State<App>) { st.log.clear() }
#[tauri::command]
fn platform() -> &'static str { std::env::consts::OS }
#[tauri::command]
fn open_settings(app: AppHandle) { show(&app, "settings") }
#[tauri::command]
fn hide_pill(app: AppHandle) { toggle(&app, Some(false)) }

/// The pill grows upwards, so its bottom edge stays where the user left it.
#[tauri::command]
fn resize_pill(app: AppHandle, height: f64) -> Res {
    let win = app.get_webview_window("pill").ok_or("no pill")?;
    let (pos, size, k) = (win.outer_position().map_err(s)?, win.outer_size().map_err(s)?, win.scale_factor().map_err(s)?);
    let height = height.clamp(56.0, 640.0);
    let grow = (height * k).round() as i32 - size.height as i32;
    if grow != 0 {
        win.set_size(LogicalSize::new(PILL_W, height)).map_err(s)?;
        win.set_position(PhysicalPosition::new(pos.x, pos.y - grow)).map_err(s)?;
    }
    Ok(())
}

// ---------- windows ----------

fn show(app: &AppHandle, label: &str) {
    if let Some(w) = app.get_webview_window(label) {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn toggle(app: &AppHandle, want: Option<bool>) {
    let Some(pill) = app.get_webview_window("pill") else { return };
    if want.unwrap_or(!pill.is_visible().unwrap_or(false)) {
        show(app, "pill");
        let _ = app.emit_to("pill", "shown", ());
    } else {
        let _ = app.emit_to("pill", "hidden", ());
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            focus::give_back(&app).await;
            let _ = pill.hide();
        });
    }
}

fn bind_hotkey(app: &AppHandle, keys: &str) -> Res {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    gs.on_shortcut(keys, |app, _, ev| {
        if ev.state == ShortcutState::Pressed {
            toggle(app, None);
        }
    }).map_err(s)
}

fn place_pill(app: &AppHandle) -> tauri::Result<()> {
    if let (Some(pill), Some(m)) = (app.get_webview_window("pill"), app.primary_monitor()?) {
        let (size, k) = (pill.outer_size()?, m.scale_factor());
        pill.set_position(PhysicalPosition::new(
            m.position().x + (m.size().width as i32 - size.width as i32) / 2,
            m.position().y + m.size().height as i32 - size.height as i32 - (110.0 * k) as i32,
        ))?;
    }
    Ok(())
}

pub fn run() {
    let settings = Settings::load();
    let (hotkey, onboarded) = (settings.hotkey.clone(), settings.onboarded);
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| toggle(app, Some(true))))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(App { settings: Mutex::new(settings), ..Default::default() })
        .invoke_handler(tauri::generate_handler![
            say, approve, stop, reset, set_speed, set_mic, voice_ready, download_voice, get_settings, save_settings, has_key, set_key,
            list_models, test_model, permissions, request_permissions, get_log, clear_log, platform, open_settings, hide_pill, resize_pill
        ])
        .on_window_event(|win, ev| {
            if let WindowEvent::CloseRequested { api, .. } = ev {
                api.prevent_close();
                let _ = win.hide();
            }
        })
        .setup(move |app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);
            let h = app.handle().clone();
            focus::watch();
            overlay::init(&h);
            place_pill(&h)?;
            let items = [("show", "Show or hide"), ("settings", "Settings…"), ("quit", "Quit Freefall")];
            let menu = Menu::new(app)?;
            for (id, text) in items {
                menu.append(&MenuItem::with_id(app, id, text, true, None::<&str>)?)?;
            }
            let mut tray = TrayIconBuilder::new().tooltip("Freefall").menu(&menu).show_menu_on_left_click(false);
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.on_menu_event(|app, e| match e.id.as_ref() {
                    "show" => toggle(app, None),
                    "settings" => show(app, "settings"),
                    _ => app.exit(0),
                })
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        toggle(tray.app_handle(), None);
                    }
                })
                .build(app)?;
            // Another app may own the shortcut; the tray still works, so don't fail to start.
            if let Err(e) = bind_hotkey(&h, &hotkey) {
                h.state::<App>().log.push("error", format!("Shortcut {hotkey} is unavailable: {e}"));
            }
            show(&h, if onboarded { "pill" } else { "settings" });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("Freefall failed to start");
}
