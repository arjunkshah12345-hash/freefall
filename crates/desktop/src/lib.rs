//! Cross-platform desktop control: accessibility, screenshots, and input.

mod a11y;
mod launch;
mod pure;
mod shot;

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use anyhow::Context;
use device_query::{DeviceQuery, DeviceState, Keycode};
use enigo::{Axis, Button, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use freefall_core::{Action, Desktop, Direction as Scroll, Permissions, Rect, Snapshot, Target};

use a11y::A11y;
#[cfg(target_os = "windows")]
use pure::windows_virtual_key;
use pure::{
    absolute_cursor, clip_restore, cursor_moved, parse_chord, ChordKey, ClipProbe, ClipRestore,
    PASTE_THRESHOLD,
};

#[cfg(not(target_os = "windows"))]
use enigo::Coordinate;

pub fn native() -> anyhow::Result<Arc<dyn Desktop>> {
    Ok(Arc::new(Native::open()?))
}

const INPUT_LANDS: Duration = Duration::from_millis(150);

struct Native {
    last_input: Mutex<Option<Instant>>,
    tx: Mutex<Option<Sender<Req>>>,
    join: Mutex<Option<JoinHandle<()>>>,
    took: Arc<Mutex<Option<Instant>>>,
    a11y: A11y,
}

enum Req {
    Run(Gesture, Sender<anyhow::Result<()>>),
    Stop,
}

enum Gesture {
    Click {
        x: i32,
        y: i32,
        button: Button,
        times: u8,
    },
    Move {
        x: i32,
        y: i32,
    },
    Drag {
        x0: i32,
        y0: i32,
        x1: i32,
        y1: i32,
    },
    Scroll {
        at: Option<(i32, i32)>,
        axis: Axis,
        amount: i32,
    },
    Text(String),
    Chord(Vec<Key>),
}

impl Native {
    fn open() -> anyhow::Result<Self> {
        let (tx, rx) = mpsc::channel();
        let (boot_tx, boot_rx) = mpsc::channel();
        let took = Arc::new(Mutex::new(None));
        let took_thread = took.clone();
        let join = thread::spawn(move || input_thread(rx, boot_tx, took_thread));
        match boot_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                let _ = join.join();
                return Err(err);
            }
            Err(_) => {
                let _ = join.join();
                anyhow::bail!("input thread exited before it was ready");
            }
        }
        Ok(Self {
            last_input: Mutex::new(None),
            tx: Mutex::new(Some(tx)),
            join: Mutex::new(Some(join)),
            took,
            a11y: A11y::new(),
        })
    }

    fn gesture(&self, gesture: Gesture) -> anyhow::Result<()> {
        let (reply_tx, reply_rx) = mpsc::channel();
        {
            let guard = self.tx.lock().map_err(|_| anyhow::anyhow!("input lock"))?;
            let tx = guard.as_ref().context("input stopped")?;
            tx.send(Req::Run(gesture, reply_tx))
                .context("input stopped")?;
        }
        let result = reply_rx.recv().context("input stopped")?;
        if let Ok(mut at) = self.last_input.lock() {
            *at = Some(Instant::now());
        }
        result
    }

    /// Apps receive typed keys through a queue, but a native press goes straight in and would overtake them.
    fn let_input_land(&self) {
        let last = self.last_input.lock().ok().and_then(|at| *at);
        if let Some(left) = last.and_then(|at| INPUT_LANDS.checked_sub(at.elapsed())) {
            thread::sleep(left);
        }
    }

    fn point(&self, target: &Target) -> anyhow::Result<(i32, i32)> {
        let rect = match target {
            Target::Element(id) => self.a11y.refresh(*id)?,
            Target::Point(x, y) => Rect {
                x: *x,
                y: *y,
                w: 0.0,
                h: 0.0,
            },
        };
        let (x, y) = rect.center();
        Ok((x.round() as i32, y.round() as i32))
    }

    fn paste(&self, text: &str) -> anyhow::Result<()> {
        // One clipboard for the whole paste. On X11 the selection disappears
        // when this value is dropped, so it has to outlive mod+v and the read.
        let mut clip = arboard::Clipboard::new().context("clipboard")?;
        let saved = match snapshot_clip(&mut clip) {
            Ok(saved) => saved,
            Err(()) => return self.gesture(Gesture::Text(text.to_string())),
        };
        clip.set_text(text).context("clipboard write")?;
        thread::sleep(Duration::from_millis(20));
        let keys = parse_chord("mod+v").context("paste chord")?;
        let typed = self.chord(&keys);
        // A busy app reads the clipboard late; restoring too soon would paste the old contents.
        thread::sleep(Duration::from_millis(300));
        restore_clip(&mut clip, saved);
        typed
    }

    fn chord(&self, keys: &[ChordKey]) -> anyhow::Result<()> {
        let mut mapped = Vec::with_capacity(keys.len());
        for key in keys {
            mapped.push(to_key(*key)?);
        }
        self.gesture(Gesture::Chord(mapped))
    }
}

impl Drop for Native {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.tx.lock() {
            if let Some(tx) = guard.take() {
                let _ = tx.send(Req::Stop);
            }
        }
        if let Ok(mut guard) = self.join.lock() {
            if let Some(join) = guard.take() {
                let _ = join.join();
            }
        }
    }
}

impl Desktop for Native {
    fn snapshot(&self, want_image: bool) -> anyhow::Result<Snapshot> {
        let screens = shot::screens()?;
        let rects: Vec<Rect> = screens.iter().map(|s| s.rect).collect();
        let deadline = Instant::now() + pure::A11Y_BUDGET;
        let mut tree = self.a11y.read(deadline, &rects);
        // Many apps build their accessibility tree only once someone asks, so the first look can come up short.
        for _ in 0..3 {
            if !tree.elements.is_empty() {
                break;
            }
            let no_app = tree.app.is_empty();
            thread::sleep(Duration::from_millis(80));
            tree = self.a11y.read(Instant::now() + pure::A11Y_RETRY, &rects);
            if !no_app {
                break;
            }
        }
        let screen = shot::containing(&screens, tree.anchor);
        let image = if want_image {
            shot::grab(&screen).ok()
        } else {
            None
        };
        Ok(Snapshot {
            app: tree.app,
            window: tree.window,
            screen: screen.rect,
            elements: tree.elements,
            image,
        })
    }

    fn perform(&self, action: &Action) -> anyhow::Result<()> {
        match action {
            Action::Click { target } => {
                if let Target::Element(id) = target {
                    self.let_input_land();
                    if self.a11y.try_press(*id) {
                        return Ok(());
                    }
                }
                let (x, y) = self.point(target)?;
                self.gesture(Gesture::Click {
                    x,
                    y,
                    button: Button::Left,
                    times: 1,
                })
            }
            Action::DoubleClick { target } => {
                let (x, y) = self.point(target)?;
                self.gesture(Gesture::Click {
                    x,
                    y,
                    button: Button::Left,
                    times: 2,
                })
            }
            Action::RightClick { target } => {
                let (x, y) = self.point(target)?;
                self.gesture(Gesture::Click {
                    x,
                    y,
                    button: Button::Right,
                    times: 1,
                })
            }
            Action::Hover { target } => {
                let (x, y) = self.point(target)?;
                self.gesture(Gesture::Move { x, y })
            }
            Action::Drag { from, to } => {
                let (x0, y0) = self.point(from)?;
                let (x1, y1) = self.point(to)?;
                self.gesture(Gesture::Drag { x0, y0, x1, y1 })
            }
            Action::Type { text } => {
                if text.chars().count() > PASTE_THRESHOLD {
                    self.paste(text)
                } else {
                    self.gesture(Gesture::Text(text.clone()))
                }
            }
            Action::Key { combo } => {
                let keys = parse_chord(combo).context("unknown key")?;
                self.chord(&keys)
            }
            Action::Scroll {
                target,
                direction,
                amount,
            } => {
                if *amount == 0 {
                    return Ok(());
                }
                let at = match target {
                    Some(target) => Some(self.point(target)?),
                    None => None,
                };
                let (axis, signed) = scroll_of(*direction, *amount);
                self.gesture(Gesture::Scroll {
                    at,
                    axis,
                    amount: signed,
                })
            }
            Action::Open { app } => launch::open_app(app),
            Action::Url { url } => launch::open_url(url),
            Action::Wait { ms } => {
                thread::sleep(Duration::from_millis(*ms));
                Ok(())
            }
            Action::Look
            | Action::Point { .. }
            | Action::Say { .. }
            | Action::Ask { .. }
            | Action::Confirm { .. }
            | Action::Done { .. } => {
                anyhow::bail!("action is handled by the agent, not the desktop");
            }
        }
    }

    fn user_took_over(&self, t: Instant) -> bool {
        self.took
            .lock()
            .ok()
            .and_then(|guard| *guard)
            .map(|when| when >= t)
            .unwrap_or(false)
    }

    fn permissions(&self) -> Permissions {
        permissions()
    }

    fn request_permissions(&self) {
        request_permissions()
    }
}

fn input_thread(
    rx: Receiver<Req>,
    boot: Sender<anyhow::Result<()>>,
    took: Arc<Mutex<Option<Instant>>>,
) {
    let mut settings = Settings::default();
    settings.open_prompt_to_get_permissions = false;
    let mut enigo = match Enigo::new(&settings) {
        Ok(enigo) => enigo,
        Err(err) => {
            let _ = boot.send(Err(anyhow::anyhow!("input: {err}")));
            return;
        }
    };
    let _ = boot.send(Ok(()));
    let keys = DeviceState::new();
    let mut last = enigo.location().ok().map(|(x, y)| (x as f64, y as f64));
    let mut escape_down = false;
    let mut escape_at: Option<Instant> = None;
    let mut skip_cursor = false;
    loop {
        let incoming = rx.recv_timeout(Duration::from_millis(30));
        match incoming {
            Ok(Req::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => break,
            Ok(Req::Run(gesture, reply)) => {
                let result = run_gesture(&mut enigo, gesture);
                if let Ok((x, y)) = enigo.location() {
                    last = Some((x as f64, y as f64));
                }
                skip_cursor = true;
                let _ = reply.send(result);
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
        }
        if skip_cursor {
            skip_cursor = false;
            if let Ok((x, y)) = enigo.location() {
                last = Some((x as f64, y as f64));
            }
            continue;
        }
        if let Ok((x, y)) = enigo.location() {
            let now = (x as f64, y as f64);
            if let Some(prev) = last {
                if cursor_moved(prev, now) {
                    if let Ok(mut guard) = took.lock() {
                        *guard = Some(Instant::now());
                    }
                }
            }
            last = Some(now);
        }
        let down = keys.get_keys().contains(&Keycode::Escape);
        if down && !escape_down {
            let now = Instant::now();
            if let Some(prev) = escape_at {
                if now.saturating_duration_since(prev) <= Duration::from_millis(400) {
                    if let Ok(mut guard) = took.lock() {
                        *guard = Some(now);
                    }
                    escape_at = None;
                } else {
                    escape_at = Some(now);
                }
            } else {
                escape_at = Some(now);
            }
        }
        escape_down = down;
    }
}

fn run_gesture(enigo: &mut Enigo, gesture: Gesture) -> anyhow::Result<()> {
    match gesture {
        Gesture::Move { x, y } => move_abs(enigo, x, y),
        Gesture::Click {
            x,
            y,
            button,
            times,
        } => {
            move_abs(enigo, x, y)?;
            for i in 0..times.max(1) {
                if i > 0 {
                    thread::sleep(Duration::from_millis(40));
                }
                ein(enigo.button(button, Direction::Click))?;
            }
            Ok(())
        }
        Gesture::Drag { x0, y0, x1, y1 } => {
            move_abs(enigo, x0, y0)?;
            ein(enigo.button(Button::Left, Direction::Press))?;
            // Apps only see a drag if the pointer travels while the button is down.
            let mut moved = Ok(());
            for i in 1..=4 {
                thread::sleep(Duration::from_millis(25));
                moved = move_abs(enigo, x0 + (x1 - x0) * i / 4, y0 + (y1 - y0) * i / 4);
                if moved.is_err() {
                    break;
                }
            }
            thread::sleep(Duration::from_millis(50));
            let released = ein(enigo.button(Button::Left, Direction::Release));
            moved.and(released)
        }
        Gesture::Scroll { at, axis, amount } => {
            if let Some((x, y)) = at {
                move_abs(enigo, x, y)?;
            }
            if amount != 0 {
                ein(enigo.scroll(amount, axis))?;
            }
            Ok(())
        }
        Gesture::Text(text) => ein(enigo.text(&text)),
        Gesture::Chord(keys) => press_chord(enigo, &keys),
    }
}

/// Windows `enigo` absolute moves normalize against the primary monitor and
/// omit `MOUSEEVENTF_VIRTUALDESK`, so a point on a secondary monitor never
/// lands. `SetCursorPos` takes virtual-desktop pixels, including negatives.
fn move_abs(enigo: &mut Enigo, x: i32, y: i32) -> anyhow::Result<()> {
    let (x, y) = absolute_cursor(x, y);
    #[cfg(target_os = "windows")]
    {
        let _ = enigo;
        if unsafe { SetCursorPos(x, y) } == 0 {
            anyhow::bail!("SetCursorPos");
        }
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        ein(enigo.move_mouse(x, y, Coordinate::Abs))?;
        // macOS moves the cursor a moment later, and enigo clicks wherever the cursor is.
        for _ in 0..40 {
            match enigo.location() {
                Ok((cx, cy)) if (cx - x).abs() > 1 || (cy - y).abs() > 1 => thread::sleep(Duration::from_millis(5)),
                _ => break,
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "windows")]
#[link(name = "user32")]
extern "system" {
    fn SetCursorPos(x: i32, y: i32) -> i32;
}

fn press_chord(enigo: &mut Enigo, keys: &[Key]) -> anyhow::Result<()> {
    press_keys(keys, |key, direction| ein(enigo.key(key, direction)))
}

/// Presses every modifier, clicks the last key, then releases each modifier
/// that went down, including when a later press or the click fails.
fn press_keys(
    keys: &[Key],
    mut send: impl FnMut(Key, Direction) -> anyhow::Result<()>,
) -> anyhow::Result<()> {
    if keys.is_empty() {
        anyhow::bail!("empty key");
    }
    let (mods, last) = keys.split_at(keys.len() - 1);
    let mut held = 0usize;
    let mut result = Ok(());
    for modifier in mods {
        if let Err(err) = send(*modifier, Direction::Press) {
            result = Err(err);
            break;
        }
        held += 1;
    }
    if result.is_ok() {
        result = send(last[0], Direction::Click);
    }
    for modifier in mods[..held].iter().rev() {
        let _ = send(*modifier, Direction::Release);
    }
    result
}

fn ein<T>(result: enigo::InputResult<T>) -> anyhow::Result<T> {
    result.map_err(|err| anyhow::anyhow!("{err}"))
}

fn to_key(key: ChordKey) -> anyhow::Result<Key> {
    Ok(match key {
        ChordKey::Mod => {
            #[cfg(target_os = "macos")]
            {
                Key::Meta
            }
            #[cfg(not(target_os = "macos"))]
            {
                Key::Control
            }
        }
        ChordKey::Shift => Key::Shift,
        ChordKey::Alt => Key::Alt,
        ChordKey::Control => Key::Control,
        ChordKey::Meta => Key::Meta,
        ChordKey::Return => Key::Return,
        ChordKey::Escape => Key::Escape,
        ChordKey::Tab => Key::Tab,
        ChordKey::Space => Key::Space,
        ChordKey::Backspace => Key::Backspace,
        ChordKey::Delete => Key::Delete,
        ChordKey::Up => Key::UpArrow,
        ChordKey::Down => Key::DownArrow,
        ChordKey::Left => Key::LeftArrow,
        ChordKey::Right => Key::RightArrow,
        ChordKey::Home => Key::Home,
        ChordKey::End => Key::End,
        ChordKey::PageUp => Key::PageUp,
        ChordKey::PageDown => Key::PageDown,
        ChordKey::Function(n) => function_key(n)?,
        ChordKey::Char(ch) => char_key(ch),
    })
}

fn char_key(ch: char) -> Key {
    #[cfg(target_os = "windows")]
    {
        if let Some(vk) = windows_virtual_key(ch) {
            return Key::Other(vk);
        }
        Key::Unicode(ch)
    }
    #[cfg(not(target_os = "windows"))]
    {
        Key::Unicode(ch)
    }
}

fn function_key(n: u8) -> anyhow::Result<Key> {
    Ok(match n {
        1 => Key::F1,
        2 => Key::F2,
        3 => Key::F3,
        4 => Key::F4,
        5 => Key::F5,
        6 => Key::F6,
        7 => Key::F7,
        8 => Key::F8,
        9 => Key::F9,
        10 => Key::F10,
        11 => Key::F11,
        12 => Key::F12,
        13 => Key::F13,
        14 => Key::F14,
        15 => Key::F15,
        16 => Key::F16,
        17 => Key::F17,
        18 => Key::F18,
        19 => Key::F19,
        20 => Key::F20,
        _ => anyhow::bail!("unsupported function key"),
    })
}

enum SavedClip {
    Text(String),
    Image(arboard::ImageData<'static>),
    Html(String),
    Files(Vec<std::path::PathBuf>),
    Empty,
}

fn read_probe<T>(result: Result<T, arboard::Error>) -> (ClipProbe, Option<T>) {
    match result {
        Ok(value) => (ClipProbe::Found, Some(value)),
        Err(arboard::Error::ContentNotAvailable) => (ClipProbe::Absent, None),
        Err(_) => (ClipProbe::Failed, None),
    }
}

fn snapshot_clip(clip: &mut arboard::Clipboard) -> Result<SavedClip, ()> {
    let (text_p, text) = read_probe(clip.get_text());
    let (image_p, image) = read_probe(clip.get_image());
    let (html_p, html, files_p, files) =
        if text_p == ClipProbe::Absent && image_p == ClipProbe::Absent {
            let (html_p, html) = read_probe(clip.get().html());
            let (files_p, files) = match clip.get().file_list() {
                Ok(files) if files.is_empty() => (ClipProbe::Absent, None),
                other => read_probe(other),
            };
            (html_p, html, files_p, files)
        } else {
            (ClipProbe::Absent, None, ClipProbe::Absent, None)
        };
    match clip_restore(text_p, image_p, html_p, files_p) {
        Some(ClipRestore::Text) => Ok(SavedClip::Text(text.ok_or(())?)),
        Some(ClipRestore::Image) => Ok(SavedClip::Image(image.ok_or(())?)),
        Some(ClipRestore::Html) => Ok(SavedClip::Html(html.ok_or(())?)),
        Some(ClipRestore::Files) => Ok(SavedClip::Files(files.ok_or(())?)),
        Some(ClipRestore::Empty) => Ok(SavedClip::Empty),
        None => Err(()),
    }
}

fn restore_clip(clip: &mut arboard::Clipboard, saved: SavedClip) {
    match saved {
        SavedClip::Text(prev) => {
            let _ = clip.set_text(prev);
        }
        SavedClip::Image(prev) => {
            let _ = clip.set_image(prev);
        }
        SavedClip::Html(prev) => {
            let _ = clip.set_html(prev, None::<String>);
        }
        SavedClip::Files(prev) => {
            let _ = clip.set().file_list(&prev);
        }
        SavedClip::Empty => {}
    }
}

#[cfg(test)]
mod bug_tests {
    use super::*;

    #[test]
    fn failed_modifier_press_still_releases_the_ones_that_went_down() {
        let keys = [Key::Control, Key::Shift, Key::Alt];
        let mut log = Vec::new();
        let err = press_keys(&keys, |key, dir| {
            log.push((key, dir));
            if key == Key::Shift && dir == Direction::Press {
                anyhow::bail!("press failed");
            }
            Ok(())
        })
        .unwrap_err();
        assert!(err.to_string().contains("press failed"));
        assert_eq!(
            log,
            vec![
                (Key::Control, Direction::Press),
                (Key::Shift, Direction::Press),
                (Key::Control, Direction::Release),
            ]
        );
    }

    #[test]
    fn failed_click_still_releases_modifiers() {
        let keys = [Key::Control, Key::Shift, Key::Return];
        let mut log = Vec::new();
        let err = press_keys(&keys, |key, dir| {
            log.push((key, dir));
            if dir == Direction::Click {
                anyhow::bail!("click failed");
            }
            Ok(())
        })
        .unwrap_err();
        assert!(err.to_string().contains("click failed"));
        assert_eq!(
            log,
            vec![
                (Key::Control, Direction::Press),
                (Key::Shift, Direction::Press),
                (Key::Return, Direction::Click),
                (Key::Shift, Direction::Release),
                (Key::Control, Direction::Release),
            ]
        );
    }

    #[test]
    fn chord_letters_are_virtual_keys_on_windows() {
        let key = to_key(ChordKey::Char('s')).unwrap();
        #[cfg(target_os = "windows")]
        assert_eq!(key, Key::Other(u32::from(b'S')));
        #[cfg(not(target_os = "windows"))]
        assert_eq!(key, Key::Unicode('s'));
        let digit = to_key(ChordKey::Char('7')).unwrap();
        #[cfg(target_os = "windows")]
        assert_eq!(digit, Key::Other(u32::from(b'7')));
        #[cfg(not(target_os = "windows"))]
        assert_eq!(digit, Key::Unicode('7'));
    }
}

fn scroll_of(direction: Scroll, amount: u32) -> (Axis, i32) {
    let amount = i32::try_from(amount).unwrap_or(i32::MAX);
    match direction {
        Scroll::Up => (Axis::Vertical, -amount),
        Scroll::Down => (Axis::Vertical, amount),
        Scroll::Left => (Axis::Horizontal, -amount),
        Scroll::Right => (Axis::Horizontal, amount),
    }
}

/// Works before access is granted, unlike [`native`], which fails on macOS without it.
pub fn permissions() -> Permissions {
    #[cfg_attr(not(target_os = "linux"), allow(unused_mut))]
    let mut notes = Vec::new();
    #[cfg(target_os = "linux")]
    if std::env::var_os("WAYLAND_DISPLAY").is_some() {
        notes.push("You're on Wayland. Your desktop will ask before Freefall can control input or see the screen, and stopping with a double Escape may not work. An X11 session works best.".to_string());
    }
    Permissions {
        accessibility: A11y::new().trusted(),
        screen: a11y::screen_ok(),
        notes,
    }
}

pub fn request_permissions() {
    A11y::new().prompt();
    a11y::request_screen();
}
