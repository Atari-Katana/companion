//! TOML-backed application configuration schemas and environment override loader.
//!
//! 1. Responsibility: Defines `AppConfig`, `EngineConfig`, `TypographyConfig`, `ProgressConfig`, and `StorageConfig`.
//! 2. Why it exists: Centralizes defaults, TOML persistence, and safe env-var overrides across crates.
//! 3. Architectural boundaries: Domain Core; touches only configuration files when explicitly requested.
//! 4. Dependencies: `serde`, `toml`, `dirs`, `std::path`.
//! 5. Relationships: Consumed at startup by `crates/app` and referenced by `engine`, `storage`, `progress`, and `ui`.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::signal_rules::QuietHoursConfig;

/// Top-level application configuration persisted as TOML.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// Dreadnought inference engine connection settings.
    pub engine: EngineConfig,
    /// SQLite storage settings.
    pub storage: StorageConfig,
    /// Independent 5-role typography and user font directory settings.
    pub typography: TypographyConfig,
    /// Centralized progress tracking settings.
    pub progress: ProgressConfig,
    /// Chain of Verification caps and per-turn defaults.
    pub verify: VerifyConfig,
    /// Personal knowledge library root directory (defaults to `~/library`).
    pub library_dir: PathBuf,
    /// Signals quiet hours, focus mode, reduced motion, and context thresholds.
    #[serde(alias = "beacons")]
    pub signals: QuietHoursConfig,
}

/// Connection settings for Dreadnought (`inference-serve` or `inference-launcher`).
#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EngineConfig {
    /// Base HTTP URL without `/v1` suffix (default `http://127.0.0.1:1234`).
    pub base_url: String,
    /// Optional Bearer / `x-api-key` credential.
    pub api_key: Option<String>,
    /// Optional preferred model ID (auto-discovered via `/v1/models` when unset).
    pub model_id: Option<String>,
    /// TCP connect timeout in seconds.
    pub connect_timeout_secs: u64,
    /// Total timeout for non-streaming requests in seconds.
    pub request_timeout_secs: u64,
    /// Maximum idle gap between SSE chunks before timing out in seconds.
    pub stream_idle_timeout_secs: u64,
    /// Optional manual context-window cap overriding `/v1/models` `max_model_len`.
    pub max_context_tokens: Option<usize>,
    /// Optional base URL for an OpenAI-compatible TTS endpoint (e.g., Kokoro).
    pub tts_base_url: Option<String>,
}

/// SQLite persistence settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct StorageConfig {
    /// Path to the primary SQLite database file.
    pub database_path: PathBuf,
    /// SQLite `busy_timeout` in milliseconds.
    pub busy_timeout_ms: u64,
}

/// Five distinct UI typography roles backed by TOML configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FontRole {
    /// General application chrome, buttons, and labels.
    GeneralUi,
    /// Conversational markdown prose and user messages.
    ChatBody,
    /// Section and markdown headings.
    Headings,
    /// Inline code, telemetry counters, and timestamps.
    Monospace,
    /// Multi-line fenced code blocks.
    CodeBlocks,
}

/// Font configuration for an individual typography role.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FontRoleConfig {
    /// Primary font family name.
    pub family: String,
    /// Font size in logical pixels.
    pub size_px: f32,
    /// CSS-style numeric weight (e.g., `400.0`, `600.0`, `700.0`).
    pub weight: f32,
    /// Relative line-height multiplier (e.g., `1.4`).
    pub line_height: f32,
    /// Ordered fallback font families if the primary family is unavailable.
    pub fallbacks: Vec<String>,
}

/// Typography settings across all 5 roles plus custom user font directory.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TypographyConfig {
    /// Directory scanned for user-supplied `.ttf`/`.otf`/`.ttc` fonts.
    pub fonts_dir: PathBuf,
    /// Font settings for general UI chrome.
    pub general_ui: FontRoleConfig,
    /// Font settings for chat message bodies.
    pub chat_body: FontRoleConfig,
    /// Font settings for headings.
    pub headings: FontRoleConfig,
    /// Font settings for inline monospace text and numeric telemetry.
    pub monospace: FontRoleConfig,
    /// Font settings for fenced code blocks.
    pub code_blocks: FontRoleConfig,
}

/// Centralized progress window behavior settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProgressConfig {
    /// Duration in milliseconds an operation must remain active before the progress window opens.
    pub visibility_threshold_ms: u64,
}

/// Chain of Verification (CoV) pipeline defaults and hard execution caps.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VerifyConfig {
    /// Whether Chain of Verification starts toggled ON by default for new sessions.
    pub enabled_by_default: bool,
    /// Maximum independent verification questions generated per turn.
    pub max_questions: usize,
    /// Maximum retrieved evidence snippets inspected per question.
    pub max_evidence_per_question: usize,
    /// Completion token cap per internal verification call.
    pub max_tokens_per_step: u32,
}

impl Default for EngineConfig {
    fn default() -> Self {
        Self {
            base_url: "http://127.0.0.1:1234".to_owned(),
            api_key: None,
            model_id: None,
            connect_timeout_secs: 5,
            request_timeout_secs: 180,
            stream_idle_timeout_secs: 60,
            max_context_tokens: None,
            tts_base_url: None,
        }
    }
}

impl std::fmt::Debug for EngineConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("EngineConfig")
            .field("base_url", &self.base_url)
            .field("api_key", &self.api_key.as_ref().map(|_| "[REDACTED]"))
            .field("model_id", &self.model_id)
            .field("connect_timeout_secs", &self.connect_timeout_secs)
            .field("request_timeout_secs", &self.request_timeout_secs)
            .field("stream_idle_timeout_secs", &self.stream_idle_timeout_secs)
            .field("max_context_tokens", &self.max_context_tokens)
            .field("tts_base_url", &self.tts_base_url)
            .finish()
    }
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            database_path: default_data_dir().join("companion.db"),
            busy_timeout_ms: 5000,
        }
    }
}

impl Default for FontRoleConfig {
    fn default() -> Self {
        Self {
            family: "Sans".to_owned(),
            size_px: 14.0,
            weight: 400.0,
            line_height: 1.45,
            fallbacks: vec!["DejaVu Sans".to_owned(), "Liberation Sans".to_owned()],
        }
    }
}

impl Default for TypographyConfig {
    fn default() -> Self {
        Self {
            fonts_dir: default_config_dir().join("fonts"),
            general_ui: FontRoleConfig {
                family: "Inter".to_owned(),
                size_px: 13.5,
                weight: 400.0,
                line_height: 1.35,
                fallbacks: vec!["DejaVu Sans".to_owned(), "Noto Sans".to_owned()],
            },
            chat_body: FontRoleConfig {
                family: "Inter".to_owned(),
                size_px: 15.0,
                weight: 400.0,
                line_height: 1.55,
                fallbacks: vec!["DejaVu Sans".to_owned(), "Noto Sans".to_owned()],
            },
            headings: FontRoleConfig {
                family: "Inter".to_owned(),
                size_px: 18.0,
                weight: 600.0,
                line_height: 1.3,
                fallbacks: vec!["DejaVu Sans".to_owned(), "Noto Sans".to_owned()],
            },
            monospace: FontRoleConfig {
                family: "JetBrains Mono".to_owned(),
                size_px: 13.0,
                weight: 400.0,
                line_height: 1.4,
                fallbacks: vec!["DejaVu Sans Mono".to_owned(), "Liberation Mono".to_owned()],
            },
            code_blocks: FontRoleConfig {
                family: "JetBrains Mono".to_owned(),
                size_px: 13.0,
                weight: 400.0,
                line_height: 1.5,
                fallbacks: vec!["DejaVu Sans Mono".to_owned(), "Liberation Mono".to_owned()],
            },
        }
    }
}

impl TypographyConfig {
    /// Returns the configuration for a given [`FontRole`].
    #[must_use]
    pub fn role(&self, role: FontRole) -> &FontRoleConfig {
        match role {
            FontRole::GeneralUi => &self.general_ui,
            FontRole::ChatBody => &self.chat_body,
            FontRole::Headings => &self.headings,
            FontRole::Monospace => &self.monospace,
            FontRole::CodeBlocks => &self.code_blocks,
        }
    }
}

impl Default for ProgressConfig {
    fn default() -> Self {
        Self {
            visibility_threshold_ms: 500,
        }
    }
}

impl Default for VerifyConfig {
    fn default() -> Self {
        Self {
            enabled_by_default: false,
            max_questions: 4,
            max_evidence_per_question: 5,
            max_tokens_per_step: 512,
        }
    }
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            engine: EngineConfig::default(),
            storage: StorageConfig::default(),
            typography: TypographyConfig::default(),
            progress: ProgressConfig::default(),
            verify: VerifyConfig::default(),
            library_dir: default_library_dir(),
            signals: QuietHoursConfig::default(),
        }
    }
}

impl AppConfig {
    /// Returns the default configuration file path under the user's config directory.
    #[must_use]
    pub fn default_path() -> PathBuf {
        default_config_dir().join("config.toml")
    }

    /// Loads TOML configuration from `path`, or writes and returns defaults if `path` does not exist.
    pub fn load_or_default(path: &Path) -> Result<Self, CoreError> {
        if !path.exists() {
            let cfg = Self::default();
            cfg.save_to_path(path)?;
            return Ok(cfg);
        }
        let raw = std::fs::read_to_string(path).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        let cfg: Self = toml::from_str(&raw).map_err(|source| CoreError::TomlDeserialize {
            path: path.to_path_buf(),
            source,
        })?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Persists the configuration as formatted TOML, creating parent directories if needed.
    pub fn save_to_path(&self, path: &Path) -> Result<(), CoreError> {
        if path.as_os_str().is_empty() {
            return Err(CoreError::InvalidConfig(
                "config path must not be empty".to_owned(),
            ));
        }
        self.validate()?;
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|source| CoreError::Io {
                path: parent.to_path_buf(),
                source,
            })?;
        }
        let serialized = toml::to_string_pretty(self)?;
        std::fs::write(path, serialized).map_err(|source| CoreError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Ok(())
    }

    /// Applies runtime environment variable overrides (`DREADNOUGHT_URL`, `DREADNOUGHT_API_KEY`).
    pub fn apply_env(&mut self) {
        self.apply_env_with(|key| std::env::var(key).ok());
    }

    /// Applies environment overrides using a caller-supplied lookup function (pure and testable).
    pub fn apply_env_with<F>(&mut self, mut get_env: F)
    where
        F: FnMut(&str) -> Option<String>,
    {
        if let Some(url) = get_env("DREADNOUGHT_URL")
            && !url.trim().is_empty()
        {
            self.engine.base_url = url.trim().to_owned();
        }
        if let Some(key) = get_env("DREADNOUGHT_API_KEY")
            && !key.trim().is_empty()
        {
            self.engine.api_key = Some(key.trim().to_owned());
        }
    }

    /// Validates numeric bounds and required invariants.
    pub fn validate(&self) -> Result<(), CoreError> {
        if self.engine.base_url.trim().is_empty() {
            return Err(CoreError::InvalidConfig(
                "engine.base_url must not be empty".to_owned(),
            ));
        }
        for (name, role) in [
            ("general_ui", &self.typography.general_ui),
            ("chat_body", &self.typography.chat_body),
            ("headings", &self.typography.headings),
            ("monospace", &self.typography.monospace),
            ("code_blocks", &self.typography.code_blocks),
        ] {
            if !(6.0..=96.0).contains(&role.size_px) {
                return Err(CoreError::InvalidConfig(format!(
                    "typography.{name}.size_px must be within 6.0..=96.0"
                )));
            }
            if !(0.8..=3.0).contains(&role.line_height) {
                return Err(CoreError::InvalidConfig(format!(
                    "typography.{name}.line_height must be within 0.8..=3.0"
                )));
            }
        }
        Ok(())
    }
}

fn default_config_dir() -> PathBuf {
    dirs::config_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("companion")
}

fn default_data_dir() -> PathBuf {
    dirs::data_local_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("companion")
}

fn default_library_dir() -> PathBuf {
    dirs::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("library")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_roundtrip_and_env_override_work() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");

        let mut cfg = AppConfig::load_or_default(&path).expect("create default config");
        assert_eq!(cfg.engine.base_url, "http://127.0.0.1:1234");
        assert_eq!(cfg.progress.visibility_threshold_ms, 500);

        cfg.apply_env_with(|k| match k {
            "DREADNOUGHT_URL" => Some("http://127.0.0.1:1337".to_owned()),
            "DREADNOUGHT_API_KEY" => Some("inx-secret".to_owned()),
            _ => None,
        });
        assert_eq!(cfg.engine.base_url, "http://127.0.0.1:1337");
        assert_eq!(cfg.engine.api_key.as_deref(), Some("inx-secret"));

        cfg.save_to_path(&path).expect("save config");
        let reloaded = AppConfig::load_or_default(&path).expect("reload config");
        assert_eq!(reloaded, cfg);
    }

    #[test]
    fn invalid_font_size_fails_validation() {
        let mut cfg = AppConfig::default();
        cfg.typography.chat_body.size_px = 2.0;
        assert!(cfg.validate().is_err());
    }

    #[test]
    fn engine_context_and_tts_config_roundtrip() {
        let defaults = EngineConfig::default();
        assert_eq!(defaults.max_context_tokens, None);
        assert_eq!(defaults.tts_base_url, None);

        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("config.toml");
        let mut cfg = AppConfig::default();
        cfg.engine.max_context_tokens = Some(16_384);
        cfg.engine.tts_base_url = Some("http://127.0.0.1:8880".to_owned());
        cfg.save_to_path(&path).expect("save config");

        let reloaded = AppConfig::load_or_default(&path).expect("reload config");
        assert_eq!(reloaded.engine.max_context_tokens, Some(16_384));
        assert_eq!(
            reloaded.engine.tts_base_url.as_deref(),
            Some("http://127.0.0.1:8880")
        );
    }

    #[test]
    fn engine_config_debug_redacts_api_key() {
        let cfg = EngineConfig {
            api_key: Some("sk-super-secret-engine-token".to_owned()),
            ..EngineConfig::default()
        };
        let rendered = format!("{cfg:?}");
        assert!(rendered.contains("[REDACTED]"));
        assert!(!rendered.contains("sk-super-secret-engine-token"));
    }
}
