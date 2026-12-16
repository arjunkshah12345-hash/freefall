use crate::llm;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Provider {
    #[default]
    Openai,
    Anthropic,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub provider: Provider,
    pub base_url: String,
    pub api_key: String,
    pub model: String,
    pub speed: crate::Speed,
    pub confirm: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            provider: Provider::Openai,
            base_url: "https://api.openai.com/v1".into(),
            api_key: String::new(),
            model: "gpt-4.1".into(),
            speed: crate::Speed::Default,
            confirm: false,
        }
    }
}

pub async fn list_models(cfg: &Config) -> anyhow::Result<Vec<String>> {
    let url = match cfg.provider {
        Provider::Openai => llm::endpoint(&cfg.base_url, cfg.provider, "models"),
        Provider::Anthropic => llm::endpoint(&cfg.base_url, cfg.provider, "models"),
    };
    let v = llm::get_json(cfg, &url).await?;
    let data = v
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| anyhow::anyhow!("model list missing data"))?;
    Ok(data.iter().filter_map(|m| m.get("id")?.as_str().map(|s| s.to_string())).collect())
}

pub async fn test(cfg: &Config) -> anyhow::Result<String> {
    let (url, body) = match cfg.provider {
        Provider::Openai => (
            llm::endpoint(&cfg.base_url, cfg.provider, "chat/completions"),
            {
                let mut body = serde_json::json!({
                    "model": cfg.model,
                    "messages": [{"role": "user", "content": "Reply with exactly: ok"}],
                });
                llm::limit_tokens(cfg, &mut body, 512);
                body
            },
        ),
        Provider::Anthropic => (
            llm::endpoint(&cfg.base_url, cfg.provider, "messages"),
            serde_json::json!({
                "model": cfg.model,
                "max_tokens": 16,
                "messages": [{"role": "user", "content": "Reply with exactly: ok"}],
            }),
        ),
    };
    let v = llm::post_json(cfg, &url, body).await?;
    llm::completion_text(cfg.provider, &v)
}
