use crate::config::{Config, Provider};
use base64::Engine;
use std::time::Duration;

#[derive(Clone)]
pub(crate) struct Msg {
    pub role: String,
    pub text: String,
    pub jpeg: Option<Vec<u8>>,
}

impl Msg {
    pub fn user(text: String, jpeg: Option<Vec<u8>>) -> Self {
        Self { role: "user".into(), text, jpeg }
    }
    pub fn assistant(text: String) -> Self {
        Self { role: "assistant".into(), text, jpeg: None }
    }
}

pub(crate) fn http() -> &'static reqwest::Client {
    static CELL: std::sync::OnceLock<reqwest::Client> = std::sync::OnceLock::new();
    CELL.get_or_init(|| {
        reqwest::Client::builder()
            .user_agent("freefall")
            .pool_idle_timeout(Duration::from_secs(90))
            .tcp_keepalive(Duration::from_secs(30))
            .http2_keep_alive_interval(Duration::from_secs(20))
            .http2_keep_alive_timeout(Duration::from_secs(10))
            .http2_keep_alive_while_idle(true)
            .build()
            .expect("http client")
    })
}

pub(crate) fn endpoint(base: &str, provider: Provider, tail: &str) -> String {
    let base = base.trim_end_matches('/');
    match provider {
        Provider::Openai => format!("{base}/{tail}"),
        Provider::Anthropic if base.ends_with("/v1") => format!("{base}/{tail}"),
        Provider::Anthropic => format!("{base}/v1/{tail}"),
    }
}

pub(crate) fn request_body(cfg: &Config, system: &str, msgs: &[Msg], max_tokens: u32, allow_images: bool) -> serde_json::Value {
    let merged = merge(msgs, allow_images);
    match cfg.provider {
        Provider::Openai => {
            let mut messages = vec![serde_json::json!({"role": "system", "content": system})];
            for m in merged {
                messages.push(openai_msg(&m));
            }
            let mut body = serde_json::json!({ "model": cfg.model, "stream": true, "messages": messages });
            limit_tokens(cfg, &mut body, max_tokens);
            body
        }
        Provider::Anthropic => serde_json::json!({
            "model": cfg.model,
            "stream": true,
            "max_tokens": max_tokens,
            "system": [{
                "type": "text",
                "text": system,
                "cache_control": {"type": "ephemeral"}
            }],
            "messages": merged.iter().map(anthropic_msg).collect::<Vec<_>>(),
        }),
    }
}

/// Servers disagree on these fields, and current hosted models reject `temperature`, so it is never sent.
pub(crate) fn limit_tokens(cfg: &Config, body: &mut serde_json::Value, max_tokens: u32) {
    let openai = cfg.base_url.contains("api.openai.com");
    body[if openai { "max_completion_tokens" } else { "max_tokens" }] = max_tokens.into();
    let name = cfg.model.as_bytes();
    let reasons = cfg.model.starts_with("gpt-") && name.get(4).is_some_and(|c| (b'5'..=b'9').contains(c)) || name.first() == Some(&b'o');
    if openai && reasons {
        body["reasoning_effort"] = "low".into();
    } else if cfg.base_url.contains(":11434") {
        // Ollama: skip hidden thinking, which would delay the first action by seconds.
        body["reasoning_effort"] = "none".into();
    }
}

fn merge(msgs: &[Msg], allow_images: bool) -> Vec<Msg> {
    let mut out: Vec<Msg> = Vec::new();
    for m in msgs {
        let jpeg = if allow_images { m.jpeg.clone() } else { None };
        if let Some(prev) = out.last_mut() {
            if prev.role == m.role {
                if !prev.text.is_empty() && !m.text.is_empty() {
                    prev.text.push_str("\n\n");
                }
                prev.text.push_str(&m.text);
                if jpeg.is_some() {
                    prev.jpeg = jpeg;
                }
                continue;
            }
        }
        out.push(Msg { role: m.role.clone(), text: m.text.clone(), jpeg });
    }
    out
}

fn openai_msg(m: &Msg) -> serde_json::Value {
    if let Some(jpeg) = &m.jpeg {
        let url = format!("data:image/jpeg;base64,{}", b64(jpeg));
        serde_json::json!({
            "role": m.role,
            "content": [
                {"type": "text", "text": m.text},
                {"type": "image_url", "image_url": {"url": url}},
            ]
        })
    } else {
        serde_json::json!({"role": m.role, "content": m.text})
    }
}

fn anthropic_msg(m: &Msg) -> serde_json::Value {
    if let Some(jpeg) = &m.jpeg {
        serde_json::json!({
            "role": m.role,
            "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/jpeg", "data": b64(jpeg)}},
                {"type": "text", "text": m.text},
            ]
        })
    } else {
        serde_json::json!({"role": m.role, "content": m.text})
    }
}

fn b64(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

pub(crate) fn headers(cfg: &Config) -> anyhow::Result<reqwest::header::HeaderMap> {
    use reqwest::header::{HeaderMap, HeaderName, HeaderValue, AUTHORIZATION, CONTENT_TYPE};
    let mut h = HeaderMap::new();
    h.insert(CONTENT_TYPE, HeaderValue::from_static("application/json"));
    if cfg.api_key.is_empty() {
        if cfg.provider == Provider::Anthropic {
            h.insert(HeaderName::from_static("anthropic-version"), HeaderValue::from_static("2023-06-01"));
        }
        return Ok(h);
    }
    match cfg.provider {
        Provider::Openai => {
            h.insert(AUTHORIZATION, HeaderValue::from_str(&format!("Bearer {}", cfg.api_key))?);
        }
        Provider::Anthropic => {
            h.insert(HeaderName::from_static("x-api-key"), HeaderValue::from_str(&cfg.api_key)?);
            h.insert(HeaderName::from_static("anthropic-version"), HeaderValue::from_static("2023-06-01"));
            h.insert(
                HeaderName::from_static("anthropic-beta"),
                HeaderValue::from_static("prompt-caching-2024-07-31"),
            );
        }
    }
    Ok(h)
}

pub(crate) async fn post_json(cfg: &Config, url: &str, body: serde_json::Value) -> anyhow::Result<serde_json::Value> {
    let res = http().post(url).headers(headers(cfg)?).json(&body).send().await?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!("{status}: {text}");
    }
    Ok(serde_json::from_str(&text)?)
}

pub(crate) async fn get_json(cfg: &Config, url: &str) -> anyhow::Result<serde_json::Value> {
    let res = http().get(url).headers(headers(cfg)?).send().await?;
    let status = res.status();
    let text = res.text().await.unwrap_or_default();
    if !status.is_success() {
        anyhow::bail!("{status}: {text}");
    }
    Ok(serde_json::from_str(&text)?)
}

pub(crate) fn completion_text(provider: Provider, v: &serde_json::Value) -> anyhow::Result<String> {
    let text = match provider {
        Provider::Openai => v.pointer("/choices/0/message/content").and_then(|x| x.as_str()).map(|s| s.to_string()),
        Provider::Anthropic => v
            .get("content")
            .and_then(|c| c.as_array())
            .and_then(|a| a.iter().find_map(|b| b.get("text").and_then(|t| t.as_str())))
            .map(|s| s.to_string()),
    };
    text.ok_or_else(|| anyhow::anyhow!("empty completion"))
}

pub(crate) fn image_rejected(status: u16, body: &str) -> bool {
    if !(400..500).contains(&status) {
        return false;
    }
    let b = body.to_lowercase();
    let mentions = b.contains("image") || b.contains("vision") || b.contains("multimodal");
    let refuses = b.contains("not support")
        || b.contains("unsupported")
        || b.contains("invalid")
        || b.contains("cannot")
        || b.contains("can't")
        || b.contains("reject")
        || b.contains("unrecognized");
    mentions && refuses
}

#[derive(Debug)]
pub(crate) enum SseItem {
    Data(String),
    Done,
}

#[derive(Default)]
pub(crate) struct SseDecoder {
    buf: Vec<u8>,
}

impl SseDecoder {
    pub fn push(&mut self, chunk: &[u8]) -> Vec<SseItem> {
        self.buf.extend_from_slice(chunk);
        let mut out = Vec::new();
        while let Some(n) = find_boundary(&self.buf) {
            let block: Vec<u8> = self.buf.drain(..n).collect();
            let text = String::from_utf8_lossy(&block);
            if let Some(item) = parse_event(&text) {
                out.push(item);
            }
        }
        out
    }
}

fn find_boundary(buf: &[u8]) -> Option<usize> {
    let crlf = buf.windows(4).position(|w| w == b"\r\n\r\n").map(|i| i + 4);
    let lf = buf.windows(2).position(|w| w == b"\n\n").map(|i| i + 2);
    match (crlf, lf) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        _ => None,
    }
}

fn parse_event(block: &str) -> Option<SseItem> {
    let mut data = Vec::new();
    for line in block.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(rest) = line.strip_prefix("data:") {
            data.push(rest.strip_prefix(' ').unwrap_or(rest));
        }
    }
    if data.is_empty() {
        return None;
    }
    let joined = data.join("\n");
    if joined == "[DONE]" {
        Some(SseItem::Done)
    } else {
        Some(SseItem::Data(joined))
    }
}

pub(crate) fn extract_delta(data: &str) -> Result<Option<String>, String> {
    let v: serde_json::Value = serde_json::from_str(data).map_err(|e| e.to_string())?;
    if let Some(msg) = v.pointer("/error/message").and_then(|x| x.as_str()) {
        return Err(msg.to_string());
    }
    if v.get("type").and_then(|t| t.as_str()) == Some("error") {
        return Err("provider error".into());
    }
    if let Some(t) = v.pointer("/choices/0/delta/content").and_then(|c| c.as_str()) {
        return Ok(Some(t.to_string()));
    }
    if let Some(t) = v.pointer("/delta/text").and_then(|c| c.as_str()) {
        return Ok(Some(t.to_string()));
    }
    Ok(None)
}

#[cfg(test)]
pub(crate) fn oai_delta(text: &str) -> String {
    let data = serde_json::json!({"choices": [{"delta": {"content": text}}]});
    format!("data: {data}\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoints() {
        assert_eq!(
            endpoint("http://127.0.0.1:11434/v1", Provider::Openai, "chat/completions"),
            "http://127.0.0.1:11434/v1/chat/completions"
        );
        assert_eq!(
            endpoint("https://generativelanguage.googleapis.com/v1beta/openai", Provider::Openai, "models"),
            "https://generativelanguage.googleapis.com/v1beta/openai/models"
        );
        assert_eq!(
            endpoint("https://api.anthropic.com", Provider::Anthropic, "messages"),
            "https://api.anthropic.com/v1/messages"
        );
        assert_eq!(
            endpoint("https://api.anthropic.com/v1/", Provider::Anthropic, "models"),
            "https://api.anthropic.com/v1/models"
        );
    }

    #[test]
    fn anthropic_caches_system_and_openai_embeds_image() {
        let cfg_a = Config { provider: Provider::Anthropic, ..Config::default() };
        let cfg_o = Config::default();
        let msgs = [Msg::user("see".into(), Some(vec![1, 2, 3]))];
        let a = request_body(&cfg_a, "SYS", &msgs, 32, true);
        assert_eq!(a["system"][0]["cache_control"]["type"], "ephemeral");
        assert_eq!(a["system"][0]["text"], "SYS");
        assert_eq!(a["messages"][0]["content"][0]["type"], "image");
        let o = request_body(&cfg_o, "SYS", &msgs, 32, true);
        let url = o["messages"][1]["content"][1]["image_url"]["url"].as_str().unwrap();
        assert!(url.starts_with("data:image/jpeg;base64,"));
        let stripped = request_body(&cfg_o, "SYS", &msgs, 32, false);
        assert!(stripped["messages"][1]["content"].is_string());
    }

    #[test]
    fn sse_split_utf8_and_crlf() {
        let payload = oai_delta("type \"héllo\"\n");
        let mut dec = SseDecoder::default();
        let mut text = String::new();
        let bytes = payload.as_bytes();
        for b in bytes {
            for item in dec.push(&[*b]) {
                if let SseItem::Data(d) = item {
                    text.push_str(&extract_delta(&d).unwrap().unwrap());
                }
            }
        }
        assert_eq!(text, "type \"héllo\"\n");

        let crlf = "event: content_block_delta\r\ndata: {\"type\":\"content_block_delta\",\"delta\":{\"type\":\"text_delta\",\"text\":\"click 1\\n\"}}\r\n\r\n";
        let mut dec = SseDecoder::default();
        let items = dec.push(crlf.as_bytes());
        match &items[0] {
            SseItem::Data(d) => assert_eq!(extract_delta(d).unwrap().unwrap(), "click 1\n"),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn image_rejection_detector() {
        assert!(image_rejected(400, r#"{"error":{"message":"image input is not supported"}}"#));
        assert!(!image_rejected(401, r#"{"error":{"message":"invalid api key"}}"#));
    }
}
