//! Drop whisper hallucinations. "[BLANK_AUDIO]" always; "Thank you." only on near-silence.

pub fn accept(text: &str, near_silence: bool) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    let bare = trimmed.trim_matches(|c: char| matches!(c, '.' | '!' | '?' | ',' | ' ' | '[' | ']'));
    if bare.eq_ignore_ascii_case("BLANK_AUDIO") {
        return None;
    }
    if near_silence && bare.eq_ignore_ascii_case("thank you") {
        return None;
    }
    Some(trimmed.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drops_blank_audio() {
        assert!(accept("[BLANK_AUDIO]", false).is_none());
        assert!(accept("  [BLANK_AUDIO]. ", true).is_none());
    }

    #[test]
    fn drops_thanks_only_when_quiet() {
        assert!(accept("Thank you.", true).is_none());
        assert_eq!(accept("Thank you.", false).as_deref(), Some("Thank you."));
        assert_eq!(accept("open notes", true).as_deref(), Some("open notes"));
    }
}
