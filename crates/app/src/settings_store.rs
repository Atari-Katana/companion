//! Persisted runtime UI settings (`app_state`) and first-turn conversation auto-rename helpers.
//!
//! 1. Responsibility: Loads/persists `QuietHoursConfig`, `verify_enabled`, and `tools_enabled`, and syncs renamed conversations.
//! 2. Why it exists: Keeps `runtime.rs` and `turn_runner.rs` well below the 500-line ceiling.
//! 3. Architectural boundaries: Application runtime helpers backed by `ChatRepository`.
//! 4. Dependencies: `serde_json`, `tracing`, `companion-{core,storage,ui}`.
//! 5. Relationships: Called by `runtime.rs`, `commands.rs`, `commands_signals.rs`, and `turn_runner.rs`.

use std::path::Path;

use companion_core::tuning::{CURRENT_PROFILE_VERSION, TuningConfig};
use companion_core::{AppConfig, ConversationId, PersonaId, QuietHoursConfig, TypographyConfig};
use companion_signals::SignalService;
use companion_storage::ChatRepository;
use companion_ui::UiEvent;
use companion_ui::typography::loader::scan_and_validate_fonts;

use crate::commands::CommandContext;

const KEY_QUIET_CONFIG: &str = "signals_quiet_config";
const LEGACY_KEY_QUIET_CONFIG: &str = "beacons_quiet_config";
const KEY_VERIFY_ENABLED: &str = "verify_enabled";
const KEY_TOOLS_ENABLED: &str = "tools_enabled";
const KEY_AUTOTUNE_PROFILE: &str = "autotune_profile";

/// Restores an autotuned [`TuningConfig`] persisted in SQLite `app_state`, if valid and current.
pub(crate) async fn load_autotune_profile(repo: &ChatRepository) -> Option<TuningConfig> {
    let raw = repo.get_app_state(KEY_AUTOTUNE_PROFILE).await.ok()??;
    match TuningConfig::from_json(&raw) {
        Ok(cfg) if cfg.profile_version >= CURRENT_PROFILE_VERSION => Some(cfg),
        _ => {
            if let Ok(fresh) = TuningConfig::default().to_json() {
                persist_autotune_profile(repo, &fresh).await;
            }
            None
        }
    }
}

/// Persists serialized [`TuningConfig`] JSON to SQLite `app_state`.
pub(crate) async fn persist_autotune_profile(repo: &ChatRepository, json: &str) {
    if let Err(err) = repo.set_app_state(KEY_AUTOTUNE_PROFILE, json).await {
        tracing::warn!(%err, "Failed to persist autotune_profile");
    }
}

/// Restored persisted toggle and Quiet Hours configuration loaded at startup.
pub(crate) struct RestoredSettings {
    pub quiet: QuietHoursConfig,
    pub verify_enabled: bool,
    pub tools_enabled: bool,
}

fn parse_bool_setting(raw: &str) -> Option<bool> {
    match raw.trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Loads persisted `QuietHoursConfig`, `verify_enabled`, and `tools_enabled` from `app_state`.
pub(crate) async fn load_restored_settings(
    repo: &ChatRepository,
    defaults: &AppConfig,
) -> RestoredSettings {
    let _ = repo.reconcile_stale_streaming_messages().await;
    let raw_quiet = match repo.get_app_state(KEY_QUIET_CONFIG).await {
        Ok(Some(raw)) => Some(raw),
        _ => repo
            .get_app_state(LEGACY_KEY_QUIET_CONFIG)
            .await
            .ok()
            .flatten(),
    };
    let quiet = raw_quiet
        .and_then(|raw| SignalService::deserialize_quiet_config(&raw).ok())
        .unwrap_or_else(|| defaults.signals.clone());
    let verify_enabled = match repo.get_app_state(KEY_VERIFY_ENABLED).await {
        Ok(Some(raw)) => parse_bool_setting(&raw).unwrap_or(defaults.verify.enabled_by_default),
        _ => defaults.verify.enabled_by_default,
    };
    let tools_enabled = match repo.get_app_state(KEY_TOOLS_ENABLED).await {
        Ok(Some(raw)) => parse_bool_setting(&raw).unwrap_or(false),
        _ => false,
    };
    RestoredSettings {
        quiet,
        verify_enabled,
        tools_enabled,
    }
}

/// Persists `QuietHoursConfig` to `app_state`.
pub(crate) async fn persist_quiet_config(repo: &ChatRepository, cfg: &QuietHoursConfig) {
    match SignalService::serialize_quiet_config(cfg) {
        Ok(json) => {
            if let Err(err) = repo.set_app_state(KEY_QUIET_CONFIG, &json).await {
                tracing::warn!(%err, "Failed to persist signals_quiet_config");
            }
        }
        Err(err) => tracing::warn!(%err, "Failed to serialize QuietHoursConfig"),
    }
}

/// Persists a boolean setting (`verify_enabled` or `tools_enabled`) to `app_state`.
pub(crate) async fn persist_bool_setting(repo: &ChatRepository, key: &str, enabled: bool) {
    let json = if enabled { "true" } else { "false" };
    if let Err(err) = repo.set_app_state(key, json).await {
        tracing::warn!(%err, key, "Failed to persist boolean setting");
    }
}

/// Auto-renames default `"General"` / `"New Chat"` conversations on first message via metadata update
/// without altering active conversation selection or wiping streaming state.
pub(crate) async fn maybe_auto_rename_conversation(
    conversation_id: ConversationId,
    persona_id: PersonaId,
    user_text: &str,
    ctx: &CommandContext,
) {
    if let Some(title) = ctx.persona_mgr.active_conversation_title(conversation_id)
        && !matches!(title.as_str(), "General" | "New Chat")
    {
        return;
    }
    let Ok(convs) = ctx.repo.list_conversations(persona_id).await else {
        return;
    };
    let Some(c) = convs.iter().find(|c| c.id == conversation_id) else {
        return;
    };
    if !matches!(c.title.as_str(), "General" | "New Chat") {
        return;
    }
    let snippet: String = user_text.trim().chars().take(36).collect();
    if snippet.is_empty() {
        return;
    }
    if let Ok(updated) = ctx
        .persona_mgr
        .rename_conversation(conversation_id, &snippet)
        .await
    {
        if updated.persona.id == persona_id {
            let _ = ctx
                .event_tx
                .send(UiEvent::ConversationsUpdated {
                    persona_id,
                    conversations: updated.conversations,
                    active_conversation: updated.active_conversation,
                })
                .await;
        }
        return;
    }
    if let Err(err) = ctx
        .repo
        .rename_conversation_for_persona(persona_id, conversation_id, &snippet)
        .await
    {
        tracing::warn!(%err, %conversation_id, "Failed to auto-rename conversation");
    }
}

/// Asynchronously reloads `config.toml` typography (if present) and scans user fonts off-thread.
pub(crate) async fn reload_typography_and_fonts(
    config_path: Option<&Path>,
    fallback: &TypographyConfig,
) -> (TypographyConfig, Vec<Vec<u8>>, Vec<String>) {
    let mut warnings = Vec::new();
    let mut typography = fallback.clone();
    let resolved_path = config_path.map(Path::to_path_buf).or_else(|| {
        let def = AppConfig::default_path();
        def.exists().then_some(def)
    });

    if let Some(path) = resolved_path
        && path.exists()
    {
        match tokio::task::spawn_blocking(move || AppConfig::load_or_default(&path)).await {
            Ok(Ok(parsed)) => typography = parsed.typography,
            Ok(Err(err)) => warnings.push(format!("Config reload failed: {err}")),
            Err(err) => warnings.push(format!("Config reload task failed: {err}")),
        }
    }

    let fonts_dir = typography.fonts_dir.clone();
    match tokio::task::spawn_blocking(move || scan_and_validate_fonts(&fonts_dir)).await {
        Ok(scan) => {
            warnings.extend(scan.warnings);
            let blobs = scan
                .valid_fonts
                .into_iter()
                .map(std::borrow::Cow::into_owned)
                .collect();
            (typography, blobs, warnings)
        }
        Err(err) => {
            warnings.push(format!("Font scan task failed: {err}"));
            (typography, Vec::new(), warnings)
        }
    }
}
