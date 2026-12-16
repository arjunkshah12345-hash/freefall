use freefall_core::{Config, Provider, Speed};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// ollama, openai, anthropic, gemini, openrouter, groq or custom. API keys are stored per preset.
    pub preset: String,
    pub base_url: String,
    pub model: String,
    pub speed: Speed,
    /// Ask before every action. Risky actions always ask, whatever this says.
    pub confirm_all: bool,
    pub voice: bool,
    pub spoken_replies: bool,
    pub hotkey: String,
    pub onboarded: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            preset: "ollama".into(),
            base_url: "http://127.0.0.1:11434/v1".into(),
            model: String::new(),
            speed: Speed::Default,
            confirm_all: false,
            voice: true,
            spoken_replies: false,
            hotkey: "CmdOrCtrl+Shift+Space".into(),
            onboarded: false,
        }
    }
}

impl Settings {
    pub fn config(&self) -> anyhow::Result<Config> {
        anyhow::ensure!(!self.model.trim().is_empty(), "Choose a model in Settings first.");
        self.config_any_model()
    }
    pub fn config_any_model(&self) -> anyhow::Result<Config> {
        Ok(Config {
            provider: if self.preset == "anthropic" { Provider::Anthropic } else { Provider::Openai },
            base_url: self.base_url.trim().into(),
            api_key: if self.preset == "ollama" { String::new() } else { crate::secrets::get_api_key(&self.preset)?.unwrap_or_default() },
            model: self.model.trim().into(),
            speed: self.speed,
            confirm: self.confirm_all,
        })
    }
    pub fn load() -> Self {
        dir("").ok().and_then(|d| std::fs::read(d.join("settings.json")).ok()).and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self) -> anyhow::Result<()> {
        let path = dir("")?.join("settings.json");
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        Ok(std::fs::rename(tmp, path)?)
    }
}

pub fn dir(sub: &str) -> anyhow::Result<PathBuf> {
    let dirs = directories::ProjectDirs::from("dev", "freefall", "Freefall").ok_or_else(|| anyhow::anyhow!("no home directory"))?;
    let d = dirs.data_local_dir().join(sub);
    std::fs::create_dir_all(&d)?;
    Ok(d)
}
