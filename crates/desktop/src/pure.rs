//! Pure helpers shared by the OS backends. No I/O.
//! Several helpers are only called from the Windows or Linux backends.
#![allow(dead_code)]

use freefall_core::Rect;

pub const CURSOR_TOLERANCE_PT: f64 = 6.0;
pub const MAX_ELEMENTS: usize = 400;
pub const A11Y_BUDGET: std::time::Duration = std::time::Duration::from_millis(150);
pub const A11Y_RETRY: std::time::Duration = std::time::Duration::from_millis(600);
pub const PASTE_THRESHOLD: usize = 40;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChordKey {
    Mod,
    Shift,
    Alt,
    Control,
    Meta,
    Return,
    Escape,
    Tab,
    Space,
    Backspace,
    Delete,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
    Char(char),
}

pub fn parse_chord(combo: &str) -> Option<Vec<ChordKey>> {
    let parts: Vec<&str> = combo
        .split('+')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    parts.iter().map(|p| chord_token(p)).collect()
}

fn chord_token(tok: &str) -> Option<ChordKey> {
    let t = tok.to_ascii_lowercase();
    Some(match t.as_str() {
        "mod" => ChordKey::Mod,
        "shift" => ChordKey::Shift,
        "alt" | "option" => ChordKey::Alt,
        "ctrl" | "control" => ChordKey::Control,
        "cmd" | "command" | "meta" | "super" | "win" => ChordKey::Meta,
        "enter" | "return" => ChordKey::Return,
        "esc" | "escape" => ChordKey::Escape,
        "tab" => ChordKey::Tab,
        "space" => ChordKey::Space,
        "backspace" => ChordKey::Backspace,
        "delete" | "del" => ChordKey::Delete,
        "up" => ChordKey::Up,
        "down" => ChordKey::Down,
        "left" => ChordKey::Left,
        "right" => ChordKey::Right,
        "home" => ChordKey::Home,
        "end" => ChordKey::End,
        "pageup" => ChordKey::PageUp,
        "pagedown" => ChordKey::PageDown,
        other => {
            if let Some(n) = other.strip_prefix('f').and_then(|n| n.parse::<u8>().ok()) {
                if (1..=20).contains(&n) {
                    return Some(ChordKey::Function(n));
                }
            }
            let mut chars = other.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) => ChordKey::Char(c),
                _ => return None,
            }
        }
    })
}

pub fn cursor_moved(last: (f64, f64), now: (f64, f64)) -> bool {
    let dx = last.0 - now.0;
    let dy = last.1 - now.1;
    dx * dx + dy * dy > CURSOR_TOLERANCE_PT * CURSOR_TOLERANCE_PT
}

/// Second Escape press lands inside `window_ms` of the previous rising edge.
pub fn double_escape(prev: Option<u128>, now_ms: u128, window_ms: u128) -> bool {
    prev.map(|p| now_ms.saturating_sub(p) <= window_ms)
        .unwrap_or(false)
}

pub fn allowed_url(raw: &str) -> Option<&str> {
    let u = raw.trim();
    let rest = u
        .strip_prefix("https://")
        .or_else(|| u.strip_prefix("http://"))
        .or_else(|| u.strip_prefix("mailto:"))?;
    if rest.is_empty() || u.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return None;
    }
    Some(u)
}

pub fn fuzzy_score(query: &str, candidate: &str) -> i32 {
    let q = query.trim().to_lowercase();
    let c = candidate.trim().to_lowercase();
    if q.is_empty() || c.is_empty() {
        return 0;
    }
    if c == q {
        return 1000;
    }
    let qn = q.replace(' ', "");
    let cn = c.replace([' ', '-', '_'], "");
    if cn == qn {
        return 900;
    }
    if c.starts_with(&q) || cn.starts_with(&qn) {
        return 800 - c.len().min(200) as i32;
    }
    if c.contains(&q) || cn.contains(&qn) {
        return 500 - c.len().min(200) as i32;
    }
    let mut it = cn.chars();
    if qn.chars().all(|ch| it.any(|c| c == ch)) {
        200
    } else {
        0
    }
}

pub fn best_fuzzy<'a>(query: &str, cands: &'a [impl AsRef<str>]) -> Option<usize> {
    let mut best = 0;
    let mut idx = None;
    for (i, c) in cands.iter().enumerate() {
        let s = fuzzy_score(query, c.as_ref());
        if s > best {
            best = s;
            idx = Some(i);
        }
    }
    idx
}

/// `Name=` from a `.desktop` file. Later generic `Name=` wins over localized ones only
/// when no localized name was requested; we prefer a plain `Name=` line.
pub fn desktop_name(text: &str) -> Option<String> {
    let mut name = None;
    for line in text.lines() {
        let line = line.trim();
        if let Some(v) = line.strip_prefix("Name=") {
            name = Some(v.trim().to_string());
        }
    }
    name.filter(|s| !s.is_empty())
}

pub fn role_from_label(label: &str) -> String {
    match label {
        "push button" | "toggle button" | "button" => "button",
        "link" => "link",
        "password text" => "securetextfield",
        "entry" | "text field" | "combo box" => "textfield",
        "check box" => "checkbox",
        "radio button" => "radiobutton",
        "menu item" | "check menu item" | "radio menu item" | "menu bar item" => "menuitem",
        "page tab" => "tab",
        "label" | "static" | "heading" | "paragraph" | "text" => "text",
        "image" | "icon" | "canvas" => "image",
        "menu" | "menu bar" => "menu",
        "slider" => "slider",
        "list item" => "listitem",
        other => return other.replace(' ', ""),
    }
    .to_string()
}

/// Accessibility role. Password controls are `securetextfield` on every OS.
pub fn element_role(base: &str, password: bool) -> String {
    if password {
        "securetextfield".to_string()
    } else {
        base.to_string()
    }
}

/// Password contents stay out of [`freefall_core::Element::value`].
pub fn element_value(password: bool, value: Option<String>) -> Option<String> {
    if password {
        None
    } else {
        value.filter(|s| !s.is_empty())
    }
}

/// Windows virtual-key for a chord character. Letters use the unshifted VK
/// (`'s' -> VK_S`), so held modifiers apply. `None` when the character has no
/// stable VK and the platform should send it as Unicode.
pub fn windows_virtual_key(ch: char) -> Option<u32> {
    if ch.is_ascii_alphabetic() {
        Some(u32::from(ch.to_ascii_uppercase() as u8))
    } else if ch.is_ascii_digit() {
        Some(u32::from(ch as u8))
    } else {
        None
    }
}

/// xcap 0.10 on Linux reports logical pixels. X11 and AT-SPI use physical pixels.
pub fn scale_rect(rect: Rect, scale: f32) -> Rect {
    let scale = if scale.is_finite() && scale > 0.0 {
        f64::from(scale)
    } else {
        1.0
    };
    Rect {
        x: rect.x * scale,
        y: rect.y * scale,
        w: rect.w * scale,
        h: rect.h * scale,
    }
}

/// Absolute pointer target in virtual-desktop pixels, including monitors that
/// sit left of or past the primary. Windows `SetCursorPos` takes these as-is.
pub fn absolute_cursor(x: i32, y: i32) -> (i32, i32) {
    (x, y)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipProbe {
    Found,
    Absent,
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClipRestore {
    Text,
    Image,
    Html,
    Files,
    /// Nothing readable was on the clipboard. Do not `clear()`: that deletes
    /// formats that could not be saved.
    Empty,
}

/// `None` means the clipboard holds something that cannot be put back, so the
/// caller must type instead of pasting.
pub fn clip_restore(
    text: ClipProbe,
    image: ClipProbe,
    html: ClipProbe,
    files: ClipProbe,
) -> Option<ClipRestore> {
    if text == ClipProbe::Failed || image == ClipProbe::Failed {
        return None;
    }
    match (text, image) {
        (ClipProbe::Found, ClipProbe::Found) => None,
        (ClipProbe::Found, _) => Some(ClipRestore::Text),
        (_, ClipProbe::Found) => Some(ClipRestore::Image),
        _ => {
            if html == ClipProbe::Failed || files == ClipProbe::Failed {
                return None;
            }
            match (html, files) {
                (ClipProbe::Found, _) => Some(ClipRestore::Html),
                (_, ClipProbe::Found) => Some(ClipRestore::Files),
                _ => Some(ClipRestore::Empty),
            }
        }
    }
}

pub fn ax_role(role: &str) -> String {
    match role {
        "AXButton" | "AXPopUpButton" | "AXMenuButton" => "button",
        "AXLink" => "link",
        "AXSecureTextField" => "securetextfield",
        "AXTextField" | "AXTextArea" | "AXComboBox" | "AXSearchField" => "textfield",
        "AXCheckBox" => "checkbox",
        "AXRadioButton" => "radiobutton",
        "AXMenuItem" | "AXMenuBarItem" => "menuitem",
        "AXTab" | "AXTabGroup" => "tab",
        "AXStaticText" | "AXHeading" => "text",
        "AXImage" => "image",
        "AXMenu" | "AXMenuBar" => "menu",
        "AXSlider" => "slider",
        "AXSheet" => "sheet",
        "AXList" | "AXOutline" | "AXTable" => "list",
        "AXCell" | "AXRow" => "cell",
        other => return other.trim_start_matches("AX").to_ascii_lowercase(),
    }
    .to_string()
}

pub fn jpeg_size(w: u32, h: u32) -> (u32, u32) {
    if w <= 1280 || w == 0 {
        return (w.max(1), h.max(1));
    }
    let nh = ((h as u64 * 1280) / w as u64).max(1) as u32;
    (1280, nh)
}

pub fn intersects(a: &Rect, b: &Rect) -> bool {
    a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
}

pub fn on_screen(rect: &Rect, screens: &[Rect]) -> bool {
    if rect.w < 1.0 || rect.h < 1.0 {
        return false;
    }
    screens.is_empty() || screens.iter().any(|s| intersects(rect, s))
}

pub fn split_window_title(title: &str) -> (String, String) {
    if let Some((rest, app)) = title.rsplit_once(" - ") {
        if !rest.is_empty() && !app.is_empty() {
            return (app.to_string(), title.to_string());
        }
    }
    (title.to_string(), title.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords() {
        assert_eq!(
            parse_chord("mod+shift+s").unwrap(),
            vec![ChordKey::Mod, ChordKey::Shift, ChordKey::Char('s')]
        );
        assert_eq!(parse_chord("enter").unwrap(), vec![ChordKey::Return]);
        assert_eq!(parse_chord("F5").unwrap(), vec![ChordKey::Function(5)]);
        assert!(parse_chord("").is_none());
        assert!(parse_chord("nope").is_none());
    }

    #[test]
    fn cursor_tolerance() {
        assert!(!cursor_moved((0.0, 0.0), (6.0, 0.0)));
        assert!(cursor_moved((0.0, 0.0), (6.1, 0.0)));
    }

    #[test]
    fn escape_pair() {
        assert!(!double_escape(None, 1000, 400));
        assert!(double_escape(Some(700), 1000, 400));
        assert!(!double_escape(Some(500), 1000, 400));
    }

    #[test]
    fn urls() {
        assert!(allowed_url("https://example.com/a").is_some());
        assert!(allowed_url("mailto:a@b.c").is_some());
        assert!(allowed_url("javascript:alert(1)").is_none());
        assert!(allowed_url("file:///etc/passwd").is_none());
        assert!(allowed_url("https://").is_none());
    }

    #[test]
    fn fuzzy_and_desktop() {
        assert_eq!(fuzzy_score("Firefox", "firefox"), 1000);
        assert!(fuzzy_score("fire", "Mozilla Firefox") > fuzzy_score("fire", "Files"));
        assert_eq!(best_fuzzy("notes", &["Notes", "Calculator"]).unwrap(), 0);
        assert_eq!(
            desktop_name("[Desktop Entry]\nName=Files\nName[en]=Files\n").as_deref(),
            Some("Files")
        );
    }

    #[test]
    fn roles_and_scale() {
        assert_eq!(ax_role("AXButton"), "button");
        assert_eq!(ax_role("AXSecureTextField"), "securetextfield");
        assert_eq!(role_from_label("push button"), "button");
        assert_eq!(role_from_label("password text"), "securetextfield");
        assert_eq!(jpeg_size(2560, 1440), (1280, 720));
        assert_eq!(jpeg_size(800, 600), (800, 600));
        assert_eq!(split_window_title("Inbox - Mail").0, "Mail");
    }

    #[test]
    fn password_roles_are_securetextfield_and_hide_the_value() {
        assert_eq!(ax_role("AXSecureTextField"), "securetextfield");
        assert_eq!(role_from_label("password text"), "securetextfield");
        assert_eq!(element_role("textfield", true), "securetextfield");
        assert_eq!(element_role("textfield", false), "textfield");
        assert_eq!(element_value(true, Some("hunter2".into())), None);
        assert_eq!(
            element_value(false, Some("hi".into())).as_deref(),
            Some("hi")
        );
        assert_eq!(
            element_value(false, Some("  ".into())).as_deref(),
            Some("  ")
        );
        assert_eq!(element_value(false, Some(String::new())), None);
    }

    #[test]
    fn linux_logical_monitor_becomes_physical_pixels() {
        let logical = Rect {
            x: 1920.0,
            y: -50.0,
            w: 1920.0,
            h: 1080.0,
        };
        assert_eq!(
            scale_rect(logical, 2.0),
            Rect {
                x: 3840.0,
                y: -100.0,
                w: 3840.0,
                h: 2160.0
            }
        );
        assert_eq!(scale_rect(logical, 1.0), logical);
        assert_eq!(scale_rect(logical, 0.0), logical);
    }

    #[test]
    fn absolute_cursor_keeps_secondary_monitor_pixels() {
        assert_eq!(absolute_cursor(2000, 15), (2000, 15));
        assert_eq!(absolute_cursor(-640, 15), (-640, 15));
        let primary_w = 1920i64 - 1;
        let folded = ((2000i64 * 65535) / primary_w) as i32;
        assert!(
            folded > 65535,
            "primary-only normalization leaves the virtual desktop"
        );
        assert_ne!(absolute_cursor(2000, 15).0, folded);
    }

    #[test]
    fn paste_restores_text_or_image_and_types_when_it_cannot() {
        use ClipProbe::*;
        assert_eq!(
            clip_restore(Found, Absent, Absent, Absent),
            Some(ClipRestore::Text)
        );
        assert_eq!(
            clip_restore(Absent, Found, Absent, Absent),
            Some(ClipRestore::Image)
        );
        assert_eq!(
            clip_restore(Absent, Absent, Found, Absent),
            Some(ClipRestore::Html)
        );
        assert_eq!(
            clip_restore(Absent, Absent, Absent, Found),
            Some(ClipRestore::Files)
        );
        assert_eq!(
            clip_restore(Absent, Absent, Absent, Absent),
            Some(ClipRestore::Empty)
        );
        assert_eq!(clip_restore(Found, Found, Absent, Absent), None);
        assert_eq!(clip_restore(Absent, Failed, Absent, Absent), None);
        assert_eq!(clip_restore(Failed, Absent, Absent, Absent), None);
        assert_eq!(clip_restore(Absent, Absent, Failed, Absent), None);
    }

    #[test]
    fn windows_chord_letters_are_virtual_keys() {
        assert_eq!(windows_virtual_key('s'), Some(u32::from(b'S')));
        assert_eq!(windows_virtual_key('V'), Some(u32::from(b'V')));
        assert_eq!(windows_virtual_key('7'), Some(u32::from(b'7')));
        assert_eq!(windows_virtual_key('+'), None);
    }
}
