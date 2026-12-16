#[derive(Debug, Clone, PartialEq)]
pub(crate) enum ClickKind {
    Click,
    Double,
    Right,
    Hover,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RawTarget {
    Element(u32),
    /// Image pixels when a screenshot is attached; otherwise global points.
    Pixel(f64, f64),
    Focused,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum RawAction {
    Click(ClickKind, RawTarget),
    Drag(RawTarget, RawTarget),
    Scroll(Option<RawTarget>, crate::Direction, u32),
    Type(String),
    Key(String),
    Open(String),
    Url(String),
    Wait(u64),
    Look,
    Point(RawTarget, String),
    Say(String),
    Ask(String),
    Confirm(String),
    Done(String),
}

#[derive(Debug, Default)]
pub(crate) struct LineBuf {
    buf: String,
}

impl LineBuf {
    pub fn push(&mut self, text: &str) -> Vec<(String, RawAction)> {
        self.buf.push_str(text);
        let mut out = Vec::new();
        while let Some(i) = self.buf.find('\n') {
            let line: String = self.buf.drain(..=i).collect();
            let line = line.trim_end_matches(['\n', '\r']);
            if let Some(action) = parse_line(line) {
                out.push((line.to_string(), action));
            }
        }
        out
    }

    pub fn clear(&mut self) {
        self.buf.clear();
    }
}

pub(crate) fn parse_line(line: &str) -> Option<RawAction> {
    let line = strip_marker(line.trim());
    if line.is_empty() || line.starts_with("```") {
        return None;
    }
    let (verb, rest) = split_once_ws(line);
    let rest = rest.trim();
    match verb.to_ascii_lowercase().as_str() {
        "click" => target_only(rest).map(|t| RawAction::Click(ClickKind::Click, t)),
        "dclick" | "doubleclick" => {
            optional_target(rest).map(|t| RawAction::Click(ClickKind::Double, t))
        }
        "rclick" | "rightclick" => {
            optional_target(rest).map(|t| RawAction::Click(ClickKind::Right, t))
        }
        "hover" => optional_target(rest).map(|t| RawAction::Click(ClickKind::Hover, t)),
        "drag" => {
            let (a, rest) = parse_target(rest)?;
            let (b, rest) = parse_target(rest)?;
            blank(rest).then_some(RawAction::Drag(a, b))
        }
        "type" => one_string(rest).map(RawAction::Type),
        "key" => parse_key(rest).map(RawAction::Key),
        "scroll" => parse_scroll(rest),
        "open" => one_string(rest).map(RawAction::Open),
        "url" => one_string(rest).map(RawAction::Url),
        "wait" => parse_wait(rest).map(RawAction::Wait),
        "look" => blank(rest).then_some(RawAction::Look),
        "point" => {
            let (t, rest) = parse_target(rest)?;
            one_string(rest).map(|label| RawAction::Point(t, label))
        }
        "say" => one_string(rest).map(RawAction::Say),
        "ask" => one_string(rest).map(RawAction::Ask),
        "confirm" => one_string(rest).map(RawAction::Confirm),
        "done" => one_string(rest).map(RawAction::Done),
        _ => None,
    }
}

fn strip_marker(line: &str) -> &str {
    let t = line.trim();
    if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
        return rest.trim();
    }
    if let Some((n, rest)) = t.split_once('.') {
        if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) {
            return rest.trim();
        }
    }
    t
}

fn split_once_ws(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

fn blank(s: &str) -> bool {
    s.trim().is_empty()
}

fn optional_target(rest: &str) -> Option<RawTarget> {
    if blank(rest) {
        return Some(RawTarget::Focused);
    }
    let (t, rest) = parse_target(rest)?;
    blank(rest).then_some(t)
}

fn target_only(rest: &str) -> Option<RawTarget> {
    let (t, rest) = parse_target(rest)?;
    blank(rest).then_some(t)
}

fn parse_target(s: &str) -> Option<(RawTarget, &str)> {
    let s = s.trim_start();
    if let Some(rest) = s.strip_prefix('@') {
        let (x, rest) = take_f64(rest)?;
        let rest = rest.trim_start().strip_prefix(',')?;
        let (y, rest) = take_f64(rest.trim_start())?;
        return Some((RawTarget::Pixel(x, y), rest));
    }
    if s.as_bytes().first().is_some_and(|b| b.is_ascii_digit()) {
        let (n, rest) = take_u32(s)?;
        return Some((RawTarget::Element(n), rest));
    }
    None
}

fn take_u32(s: &str) -> Option<(u32, &str)> {
    let end = s.find(|c: char| !c.is_ascii_digit()).unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    let n: u32 = s[..end].parse().ok()?;
    Some((n, &s[end..]))
}

fn take_f64(s: &str) -> Option<(f64, &str)> {
    let end = s.find(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')).unwrap_or(s.len());
    if end == 0 {
        return None;
    }
    let n: f64 = s[..end].parse().ok()?;
    if !n.is_finite() {
        return None;
    }
    Some((n, &s[end..]))
}

fn one_string(rest: &str) -> Option<String> {
    let (value, rest) = take_json_string(rest.trim_start())?;
    blank(rest).then_some(value)
}

fn take_json_string(s: &str) -> Option<(String, &str)> {
    let n = json_string_end(s)?;
    let value = serde_json::from_str::<String>(&s[..n]).ok()?;
    Some((value, &s[n..]))
}

/// Byte index just past a JSON string, including the closing quote.
fn json_string_end(s: &str) -> Option<usize> {
    let b = s.as_bytes();
    if b.first() != Some(&b'"') {
        return None;
    }
    let mut i = 1;
    while i < b.len() {
        match b[i] {
            b'"' => return Some(i + 1),
            b'\\' => {
                let next = *b.get(i + 1)?;
                i += if next == b'u' { 6 } else { 2 };
            }
            _ => i += 1,
        }
    }
    None
}

fn parse_key(rest: &str) -> Option<String> {
    let rest = rest.trim();
    if rest.is_empty() || rest.split_whitespace().count() != 1 {
        return None;
    }
    let combo = rest.split_whitespace().next()?;
    if combo.chars().all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-') {
        Some(combo.to_string())
    } else {
        None
    }
}

fn parse_wait(rest: &str) -> Option<u64> {
    let mut parts = rest.split_whitespace();
    let ms: u64 = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some(ms)
}

fn parse_scroll(rest: &str) -> Option<RawAction> {
    let (target, rest) = if let Some((t, r)) = parse_target(rest) {
        (Some(t), r.trim_start())
    } else {
        (None, rest)
    };
    let mut parts = rest.split_whitespace();
    let dir = match parts.next()?.to_ascii_lowercase().as_str() {
        "up" => crate::Direction::Up,
        "down" => crate::Direction::Down,
        "left" => crate::Direction::Left,
        "right" => crate::Direction::Right,
        _ => return None,
    };
    let amount: u32 = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some(RawAction::Scroll(target, dir, amount))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn only(line: &str) -> RawAction {
        parse_line(line).unwrap_or_else(|| panic!("parse {line}"))
    }

    #[test]
    fn verbs() {
        assert_eq!(only("click 12"), RawAction::Click(ClickKind::Click, RawTarget::Element(12)));
        assert_eq!(only("click @640,400"), RawAction::Click(ClickKind::Click, RawTarget::Pixel(640.0, 400.0)));
        assert_eq!(only("dclick"), RawAction::Click(ClickKind::Double, RawTarget::Focused));
        assert_eq!(only("dclick 3"), RawAction::Click(ClickKind::Double, RawTarget::Element(3)));
        assert_eq!(only("rclick @1,2"), RawAction::Click(ClickKind::Right, RawTarget::Pixel(1.0, 2.0)));
        assert_eq!(only("hover 4"), RawAction::Click(ClickKind::Hover, RawTarget::Element(4)));
        assert_eq!(
            only("drag 3 9"),
            RawAction::Drag(RawTarget::Element(3), RawTarget::Element(9))
        );
        assert_eq!(
            only("drag @1,2 @3,4"),
            RawAction::Drag(RawTarget::Pixel(1.0, 2.0), RawTarget::Pixel(3.0, 4.0))
        );
        assert_eq!(only("type \"text\\n\""), RawAction::Type("text\n".into()));
        assert_eq!(only("type \"say \\\"hi\\\"\""), RawAction::Type("say \"hi\"".into()));
        assert_eq!(only("key mod+s"), RawAction::Key("mod+s".into()));
        assert_eq!(only("key enter"), RawAction::Key("enter".into()));
        assert_eq!(
            only("scroll 12 down 3"),
            RawAction::Scroll(Some(RawTarget::Element(12)), crate::Direction::Down, 3)
        );
        assert_eq!(only("scroll down 3"), RawAction::Scroll(None, crate::Direction::Down, 3));
        assert_eq!(
            only("scroll @10,20 up 1"),
            RawAction::Scroll(Some(RawTarget::Pixel(10.0, 20.0)), crate::Direction::Up, 1)
        );
        assert_eq!(only("open \"Safari\""), RawAction::Open("Safari".into()));
        assert_eq!(only("url \"https://example.com\""), RawAction::Url("https://example.com".into()));
        assert_eq!(only("wait 300"), RawAction::Wait(300));
        assert_eq!(only("look"), RawAction::Look);
        assert_eq!(only("point 12 \"label\""), RawAction::Point(RawTarget::Element(12), "label".into()));
        assert_eq!(only("say \"hello\""), RawAction::Say("hello".into()));
        assert_eq!(only("ask \"which?\""), RawAction::Ask("which?".into()));
        assert_eq!(only("confirm \"send it\""), RawAction::Confirm("send it".into()));
        assert_eq!(only("done \"summary\""), RawAction::Done("summary".into()));
        assert_eq!(only("- click 1"), only("click 1"));
        assert_eq!(only("1. click 1"), only("click 1"));
    }

    #[test]
    fn ignores_prose_blanks_and_fences() {
        assert!(parse_line("").is_none());
        assert!(parse_line("   ").is_none());
        assert!(parse_line("```").is_none());
        assert!(parse_line("```dsl").is_none());
        assert!(parse_line("I will click the button").is_none());
        assert!(parse_line("click the button").is_none());
        assert!(parse_line("key press enter please").is_none());
    }

    #[test]
    fn split_chunks_and_utf8() {
        let mut buf = LineBuf::default();
        let mut got = Vec::new();
        for chunk in ["cli", "ck 12\n", "type \"hé", "llo\"\n", "look\n"] {
            got.extend(buf.push(chunk).into_iter().map(|(_, a)| a));
        }
        assert_eq!(
            got,
            vec![
                RawAction::Click(ClickKind::Click, RawTarget::Element(12)),
                RawAction::Type("héllo".into()),
                RawAction::Look,
            ]
        );
    }

    #[test]
    fn fences_do_not_hide_actions() {
        let mut buf = LineBuf::default();
        let text = "```\nclick 1\n```\n";
        let got: Vec<_> = buf.push(text).into_iter().map(|(_, a)| a).collect();
        assert_eq!(got, vec![RawAction::Click(ClickKind::Click, RawTarget::Element(1))]);
    }
}
