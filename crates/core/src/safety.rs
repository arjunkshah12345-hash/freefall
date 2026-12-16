use crate::{Action, Element, Rect, Snapshot, Target};

/// `Some(reason)` when the action must wait for the user. Independent of the model.
pub(crate) fn approval_reason(action: &Action, snap: &Snapshot, confirm: bool) -> Option<String> {
    if let Some(reason) = classify(action, snap) {
        return Some(reason);
    }
    if confirm && gated(action) {
        return Some("confirmation required".into());
    }
    None
}

fn gated(action: &Action) -> bool {
    matches!(
        action,
        Action::Click { .. }
            | Action::DoubleClick { .. }
            | Action::RightClick { .. }
            | Action::Hover { .. }
            | Action::Drag { .. }
            | Action::Type { .. }
            | Action::Key { .. }
            | Action::Scroll { .. }
            | Action::Open { .. }
            | Action::Url { .. }
    )
}

fn classify(action: &Action, snap: &Snapshot) -> Option<String> {
    let blob = format!("{} {}", snap.app, snap.window).to_lowercase();
    let terminal = is_terminal(&blob);
    let chat = is_chat(&blob);
    let files = is_files(&blob);
    let security = is_security(&blob);

    match action {
        Action::Type { text } => {
            if focused_password(snap) {
                return Some("typing into a password field".into());
            }
            if text_has_newline(text) && terminal {
                return Some("terminal command".into());
            }
            if text_has_newline(text) && chat {
                return Some("sending a message".into());
            }
            None
        }
        Action::Key { combo } => key_reason(combo, terminal, chat, files).or_else(|| focus_reason(combo, snap, security)),
        Action::Click { target } | Action::DoubleClick { target } | Action::RightClick { target } => {
            click_reason(target, snap, &blob, terminal, chat, files, security)
        }
        Action::Drag { to, .. } => {
            if target_element(to, snap).is_some_and(|el| name_has(el, &["trash", "bin", "delete", "recycle"])) {
                Some("delete or overwrite".into())
            } else {
                None
            }
        }
        _ => None,
    }
}

fn key_reason(combo: &str, terminal: bool, chat: bool, files: bool) -> Option<String> {
    let parts = norm_key(combo);
    let has = |p: &str| parts.iter().any(|x| x == p);
    let enter = has("enter");
    let modified_enter = enter && has("mod");
    let shift_enter = enter && has("shift") && !has("mod");
    if modified_enter {
        return Some("sending a message".into());
    }
    if enter && !shift_enter && terminal {
        return Some("terminal command".into());
    }
    if enter && !shift_enter && chat {
        return Some("sending a message".into());
    }
    let deleting = has("delete") || has("backspace");
    if deleting && files {
        return Some("delete or overwrite".into());
    }
    None
}

/// Enter and Space press whatever button has focus.
fn focus_reason(combo: &str, snap: &Snapshot, security: bool) -> Option<String> {
    let parts = norm_key(combo);
    if !parts.iter().any(|p| p == "enter" || p == "space") {
        return None;
    }
    snap.elements.iter().filter(|e| e.focused && clickable(e)).find_map(|e| element_reason(e, security))
}

/// Keys whose effect depends on what has focus.
pub(crate) fn acts_on_focus(combo: &str) -> bool {
    norm_key(combo).iter().any(|p| matches!(p.as_str(), "enter" | "space" | "delete" | "backspace"))
}

pub(crate) fn is_input(el: &Element) -> bool {
    let r = el.role.to_lowercase();
    is_password(el) || ["textfield", "textarea", "searchfield", "combobox", "entry"].iter().any(|k| r.contains(k))
}

fn click_reason(
    target: &Target,
    snap: &Snapshot,
    blob: &str,
    terminal: bool,
    chat: bool,
    files: bool,
    security: bool,
) -> Option<String> {
    match target_element(target, snap) {
        Some(el) if is_input(el) => None,
        Some(el) => element_reason(el, security).or_else(|| {
            // A click on a label or icon lands on the control around it.
            let (x, y) = match target {
                Target::Point(x, y) => (*x, *y),
                Target::Element(_) => el.rect.center(),
            };
            snap.elements.iter().filter(|e| contains(&e.rect, x, y)).find_map(|e| element_reason(e, security))
        }),
        None => {
            let sensitive = terminal || chat || files || security || blob.contains("checkout") || blob.contains("payment");
            if sensitive && matches!(target, Target::Point(_, _)) {
                Some(format!("unknown target in {}", snap.app))
            } else {
                None
            }
        }
    }
}

fn element_reason(el: &Element, security: bool) -> Option<String> {
    if security && clickable(el) {
        return Some("permission or security setting".into());
    }
    // Long text is prose that happens to contain a word like "share"; short text may be a custom button.
    if !clickable(el) && (is_input(el) || el.name.split_whitespace().count() > 3) {
        return None;
    }
    if name_has(el, &["buy", "purchase", "pay", "checkout", "check out", "place order", "subscribe", "donate"]) {
        return Some("purchase or payment".into());
    }
    if name_has(el, &["delete", "empty trash", "empty bin", "erase", "overwrite", "move to trash", "move to bin", "replace"]) {
        return Some("delete or overwrite".into());
    }
    if name_has(el, &["sign out", "log out", "logout", "sign off", "log off"]) {
        return Some("signing out".into());
    }
    if name_has(el, &["post", "tweet", "publish", "share"]) {
        return Some("posting".into());
    }
    if name_has(el, &["send", "reply", "submit", "comment"]) {
        return Some("sending a message".into());
    }
    None
}

fn target_element<'a>(target: &Target, snap: &'a Snapshot) -> Option<&'a Element> {
    match target {
        Target::Element(id) => snap.elements.iter().find(|e| e.id == *id),
        Target::Point(x, y) => hit(snap, *x, *y),
    }
}

fn hit<'a>(snap: &'a Snapshot, x: f64, y: f64) -> Option<&'a Element> {
    snap.elements
        .iter()
        .filter(|e| contains(&e.rect, x, y))
        .min_by(|a, b| {
            let aa = a.rect.w * a.rect.h;
            let bb = b.rect.w * b.rect.h;
            aa.partial_cmp(&bb).unwrap_or(std::cmp::Ordering::Equal)
        })
}

fn contains(r: &Rect, x: f64, y: f64) -> bool {
    x >= r.x && y >= r.y && x < r.x + r.w && y < r.y + r.h
}

fn clickable(el: &Element) -> bool {
    let r = el.role.to_lowercase();
    ["button", "link", "menuitem", "checkbox", "switch", "tab", "toggle"].iter().any(|k| r.contains(k))
}

fn name_has(el: &Element, phrases: &[&str]) -> bool {
    let n = el.name.to_lowercase();
    phrases.iter().any(|p| phrase(&n, p))
}

fn phrase(hay: &str, needle: &str) -> bool {
    if needle.contains(' ') {
        return hay.contains(needle);
    }
    hay.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == needle)
}

pub(crate) fn focused_password(snap: &Snapshot) -> bool {
    // If focus is unknown, assume the worst.
    let unknown = !snap.elements.iter().any(|e| e.focused);
    snap.elements.iter().any(|e| (e.focused || unknown) && is_password(e))
}

fn is_password(el: &Element) -> bool {
    let role = el.role.to_lowercase();
    let name = el.name.to_lowercase();
    role.contains("password") || role.contains("securetext") || name.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "password")
}

fn text_has_newline(text: &str) -> bool {
    text.contains('\n') || text.contains('\r')
}

fn norm_key(combo: &str) -> Vec<String> {
    combo
        .to_lowercase()
        .split('+')
        .map(|p| match p.trim() {
            "cmd" | "command" | "meta" | "super" | "win" | "windows" | "ctrl" | "control" => "mod",
            "return" | "linefeed" => "enter",
            "del" | "forwarddelete" => "delete",
            "option" | "alt" => "alt",
            other => other,
        })
        .filter(|p| !p.is_empty())
        .map(|p| p.to_string())
        .collect()
}

fn is_terminal(blob: &str) -> bool {
    const N: &[&str] = &[
        "terminal", "iterm", "warp", "alacritty", "kitty", "wezterm", "ghostty", "powershell", "pwsh", "openconsole", "conhost", "mintty",
        "windowsterminal", "windows terminal", "gnome-terminal", "konsole", "xterm", "tilix",
        "terminator", "tabby",
    ];
    N.iter().any(|n| blob.contains(n)) || blob.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "cmd")
}

fn is_chat(blob: &str) -> bool {
    const N: &[&str] = &[
        "messages", "slack", "discord", "teams", "telegram", "whatsapp", "signal", "imessage",
        "messenger", "skype", "mail", "outlook", "gmail", "thunderbird", "spark", "mimestream",
        "superhuman", "airmail",
    ];
    N.iter().any(|n| blob.contains(n))
}

fn is_files(blob: &str) -> bool {
    const N: &[&str] = &["finder", "explorer", "file explorer", "nautilus", "dolphin", "thunar", "nemo"];
    N.iter().any(|n| blob.contains(n)) || blob.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == "files")
}

fn is_security(blob: &str) -> bool {
    const N: &[&str] = &[
        "privacy", "security", "firewall", "permission", "full disk", "screen recording",
        "accessibility", "lock screen", "passcode", "touch id", "face id", "would like to",
        "wants to access",
    ];
    N.iter().any(|n| blob.contains(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Action, Element, Rect, Snapshot, Target};

    fn rect(x: f64, y: f64, w: f64, h: f64) -> Rect {
        Rect { x, y, w, h }
    }

    fn el(id: u32, role: &str, name: &str, r: Rect) -> Element {
        Element { id, role: role.into(), name: name.into(), value: None, rect: r, enabled: true, focused: false }
    }

    fn snap(app: &str, window: &str, elements: Vec<Element>) -> Snapshot {
        Snapshot { app: app.into(), window: window.into(), screen: rect(0.0, 0.0, 1000.0, 800.0), elements, image: None }
    }

    fn click(id: u32) -> Action {
        Action::Click { target: Target::Element(id) }
    }

    #[test]
    fn table() {
        let send = el(1, "button", "Send", rect(10.0, 10.0, 40.0, 20.0));
        let ok = el(2, "button", "OK", rect(100.0, 100.0, 40.0, 20.0));
        let save = el(3, "button", "Save", rect(200.0, 10.0, 40.0, 20.0));
        let trash = el(4, "button", "Empty Trash", rect(300.0, 10.0, 80.0, 20.0));
        let buy = el(5, "button", "Buy Now", rect(400.0, 10.0, 80.0, 20.0));
        let out = el(6, "menuitem", "Sign Out", rect(10.0, 40.0, 80.0, 20.0));
        let pass = {
            let mut e = el(7, "securetextfield", "Password", rect(10.0, 80.0, 120.0, 24.0));
            e.focused = true;
            e
        };
        let field = {
            let mut e = el(8, "textfield", "Note", rect(10.0, 120.0, 120.0, 24.0));
            e.focused = true;
            e
        };
        let bin = el(9, "button", "Trash", rect(500.0, 500.0, 40.0, 40.0));
        let toggle = el(10, "checkbox", "Microphone", rect(10.0, 10.0, 20.0, 20.0));

        let mail = snap("Mail", "Inbox", vec![send.clone(), save.clone()]);
        assert_eq!(approval_reason(&click(1), &mail, false).as_deref(), Some("sending a message"));
        assert_eq!(approval_reason(&click(3), &mail, false), None);

        let notes = snap("Notes", "Untitled", vec![ok.clone(), field.clone()]);
        assert_eq!(approval_reason(&click(2), &notes, false), None);
        assert_eq!(
            approval_reason(&Action::Type { text: "hello".into() }, &notes, false),
            None
        );
        assert_eq!(
            approval_reason(&Action::Key { combo: "enter".into() }, &notes, false),
            None
        );
        assert_eq!(
            approval_reason(&Action::Key { combo: "delete".into() }, &notes, false),
            None
        );
        assert_eq!(
            approval_reason(&Action::Key { combo: "mod+enter".into() }, &notes, false).as_deref(),
            Some("sending a message")
        );

        let pw = snap("Safari", "Login", vec![pass]);
        assert_eq!(
            approval_reason(&Action::Type { text: "secret".into() }, &pw, false).as_deref(),
            Some("typing into a password field")
        );

        let term = snap("Terminal", "zsh", vec![field.clone()]);
        assert_eq!(
            approval_reason(&Action::Key { combo: "enter".into() }, &term, false).as_deref(),
            Some("terminal command")
        );
        assert_eq!(
            approval_reason(&Action::Type { text: "ls\n".into() }, &term, false).as_deref(),
            Some("terminal command")
        );
        assert_eq!(approval_reason(&Action::Type { text: "ls".into() }, &term, false), None);

        let slack = snap("Slack", "general", vec![field.clone()]);
        assert_eq!(
            approval_reason(&Action::Type { text: "hello\n".into() }, &slack, false).as_deref(),
            Some("sending a message")
        );
        assert_eq!(approval_reason(&Action::Type { text: "hello".into() }, &slack, false), None);

        let finder = snap("Finder", "Desktop", vec![trash.clone(), bin.clone()]);
        assert_eq!(
            approval_reason(&Action::Key { combo: "delete".into() }, &finder, false).as_deref(),
            Some("delete or overwrite")
        );
        assert_eq!(approval_reason(&click(4), &finder, false).as_deref(), Some("delete or overwrite"));
        assert_eq!(
            approval_reason(
                &Action::Drag { from: Target::Element(2), to: Target::Element(9) },
                &snap("Finder", "Desktop", vec![ok.clone(), bin.clone()]),
                false
            )
            .as_deref(),
            Some("delete or overwrite")
        );

        let shop = snap("Safari", "Cart", vec![buy.clone()]);
        assert_eq!(approval_reason(&click(5), &shop, false).as_deref(), Some("purchase or payment"));

        let acct = snap("Safari", "Account", vec![out.clone()]);
        assert_eq!(approval_reason(&click(6), &acct, false).as_deref(), Some("signing out"));

        let priv_win = snap("System Settings", "Privacy & Security", vec![toggle.clone()]);
        assert_eq!(
            approval_reason(&click(10), &priv_win, false).as_deref(),
            Some("permission or security setting")
        );

        let point_send = Action::Click { target: Target::Point(20.0, 15.0) };
        assert_eq!(approval_reason(&point_send, &mail, false).as_deref(), Some("sending a message"));
        let point_gap = Action::Click { target: Target::Point(900.0, 700.0) };
        assert_eq!(
            approval_reason(&point_gap, &mail, false).as_deref(),
            Some("unknown target in Mail")
        );
        assert_eq!(approval_reason(&point_gap, &notes, false), None);
        let point_save = Action::Click { target: Target::Point(210.0, 15.0) };
        assert_eq!(approval_reason(&point_save, &mail, false), None);

        assert_eq!(
            approval_reason(&click(2), &notes, true).as_deref(),
            Some("confirmation required")
        );
    }

    #[test]
    fn dangerous_label_is_not_exempt() {
        let label = el(1, "text", "Send", rect(12.0, 12.0, 16.0, 10.0));
        let button = el(2, "button", "Send", rect(10.0, 10.0, 40.0, 20.0));
        let mail = snap("Mail", "Inbox", vec![button, label]);
        let point = Action::Click { target: Target::Point(18.0, 16.0) };
        assert_eq!(approval_reason(&point, &mail, false).as_deref(), Some("sending a message"));
        assert_eq!(approval_reason(&click(1), &mail, false).as_deref(), Some("sending a message"));

        let buy = el(3, "text", "Buy Now", rect(12.0, 12.0, 30.0, 10.0));
        let shop = snap("Safari", "Cart", vec![el(4, "button", "Buy Now", rect(10.0, 10.0, 80.0, 24.0)), buy]);
        assert_eq!(
            approval_reason(&Action::Click { target: Target::Point(20.0, 16.0) }, &shop, false).as_deref(),
            Some("purchase or payment")
        );
    }

    #[test]
    fn enter_on_focused_dangerous_button() {
        let mut buy = el(5, "button", "Buy Now", rect(10.0, 10.0, 80.0, 24.0));
        buy.focused = true;
        let shop = snap("Safari", "Cart", vec![buy]);
        assert_eq!(
            approval_reason(&Action::Key { combo: "enter".into() }, &shop, false).as_deref(),
            Some("purchase or payment")
        );
        let mut send = el(1, "button", "Send", rect(10.0, 10.0, 40.0, 20.0));
        send.focused = true;
        let browser = snap("Safari", "Compose", vec![send]);
        assert_eq!(
            approval_reason(&Action::Key { combo: "return".into() }, &browser, false).as_deref(),
            Some("sending a message")
        );
    }
}
