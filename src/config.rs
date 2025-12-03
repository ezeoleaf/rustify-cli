use anyhow::{Context, Result};
use log::info;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub spotify: SpotifyConfig,
    pub audio: AudioConfig,
    pub ui: UiConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SpotifyConfig {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub username: Option<String>, // Legacy, deprecated
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password: Option<String>, // Legacy, deprecated

    // OAuth2 credentials
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub client_secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub access_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub refresh_token: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub token_expires_at: Option<i64>, // Unix timestamp when token expires

    pub device_name: String,
    pub bitrate: String, // "96", "160", "320"
    pub volume: u16,     // 0-65535
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioConfig {
    pub backend: String, // "rodio" or "cpal"
    pub device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UiConfig {
    pub theme: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            spotify: SpotifyConfig {
                username: None,
                password: None,
                client_id: None,
                client_secret: None,
                access_token: None,
                refresh_token: None,
                token_expires_at: None,
                device_name: "rustify-cli".to_string(),
                bitrate: "320".to_string(),
                volume: 65535,
            },
            audio: AudioConfig {
                backend: "rodio".to_string(),
                device: None,
            },
            ui: UiConfig {
                theme: "default".to_string(),
            },
        }
    }
}

impl Config {
    pub fn load_or_create<P: AsRef<Path>>(path: P) -> Result<Self> {
        let path = path.as_ref();
        info!("Loading config from: {:?}", path);
        // Create parent directory if it doesn't exist
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .with_context(|| format!("Failed to create config directory: {:?}", parent))?;
        }

        if path.exists() {
            let content = fs::read_to_string(path)
                .with_context(|| format!("Failed to read config file: {:?}", path))?;
            let config: Config = toml::from_str(&content)
                .with_context(|| format!("Failed to parse config file: {:?}", path))?;
            Ok(config)
        } else {
            let config = Config::default();
            let content =
                toml::to_string_pretty(&config).context("Failed to serialize default config")?;
            fs::write(path, content)
                .with_context(|| format!("Failed to write config file: {:?}", path))?;
            Ok(config)
        }
    }

    pub fn save<P: AsRef<Path>>(&self, path: P) -> Result<()> {
        let path = path.as_ref();
        let content = toml::to_string_pretty(self).context("Failed to serialize config")?;
        fs::write(path, content)
            .with_context(|| format!("Failed to write config file: {:?}", path))?;
        Ok(())
    }
}
