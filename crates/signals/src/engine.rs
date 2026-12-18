//! Core Signals anti-fatigue engine, Quiet Hours gate, startup reconciliation, and context formatter.
//!
//! 1. Responsibility: Deduplicates signals, enforces cooldowns/rate limits, evaluates ticks, and formats `[ACTIVE SIGNALS]`.
//! 2. Why it exists: Centralizes proactive signaling without flooding the user or leaking persona state.
//! 3. Architectural boundaries: Service layer orchestrating `SignalRepository`, `CalendarRepository`, and `EventBus`.
//! 4. Dependencies: `chrono`, `companion-{core,storage}`, `tokio`, `tracing`, `crate::{error,lifecycle,salience}`.
//! 5. Relationships: Triggered by `SignalEvaluatorSubscriber`, `producers`, UI commands, and Rig signal tools.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, Local, TimeDelta, Utc};
use companion_core::{
    DomainEvent, EventBus, PersonaId, QuietHoursConfig, Signal, SignalEvent, SignalId, SignalKind,
    SignalRule, SignalScope, SignalSeverity, SignalState, SourceRef,
};
use companion_storage::{CalendarRepository, Database, SignalRepository};

use crate::error::SignalError;
use crate::lifecycle::{
    TransitionAction, is_entity_dedup_kind, same_dismissed_instance, validate_and_apply_transition,
};
use crate::salience::score_signal_salience;

const CUSTOM_RATE_LIMIT_MAX: usize = 5;
const CUSTOM_RATE_LIMIT_WINDOW_SECS: i64 = 600;

/// Unpersisted candidate draft fed into [`SignalService::emit_or_update`].
#[derive(Debug, Clone)]
pub struct SignalDraft {
    /// Scope ownership (`Global` or `Persona(id)`).
    pub scope: SignalScope,
    /// Structured kind payload.
    pub kind: SignalKind,
    /// Severity tier.
    pub severity: SignalSeverity,
    /// Deterministic deduplication key across open states.
    pub dedup_key: String,
    /// Concise title (clamped to 80 chars).
    pub title: String,
    /// Summary text (clamped to 240 chars).
    pub summary: String,
    /// Navigation target.
    pub source_ref: SourceRef,
    /// Optional automatic expiration time.
    pub expires_at: Option<DateTime<Utc>>,
    /// Optional override for `inject_into_context` (uses `SignalRule` default when `None`).
    pub inject_override: Option<bool>,
}

/// Outcome returned by [`SignalService::emit_or_update`].
#[derive(Debug, Clone)]
pub struct EmitOutcome {
    /// Persisted/updated signal (`None` if disabled by rule, below `min_severity`, or inside cooldown window).
    pub signal: Option<Signal>,
    /// Whether this signal should display a transient `Urgent`/`Critical` toast immediately.
    pub should_toast: bool,
}

/// Report returned by [`SignalService::evaluate_tick`].
#[derive(Debug, Clone, Default)]
pub struct TickEvaluationSummary {
    /// Count of signals whose state changed or escalated.
    pub changed_count: usize,
    /// Non-suppressed `Urgent` or `Critical` signals eligible for transient toast display.
    pub toast_candidates: Vec<Signal>,
}

/// Thread-safe Signals orchestrator.
#[derive(Clone)]
pub struct SignalService {
    pub(crate) repo: SignalRepository,
    pub(crate) cal_repo: CalendarRepository,
    pub(crate) event_bus: EventBus,
    pub(crate) quiet_cfg: Arc<RwLock<QuietHoursConfig>>,
    custom_timestamps: Arc<Mutex<Vec<DateTime<Utc>>>>,
}

impl SignalService {
    /// Builds a [`SignalService`] backed by SQLite repositories, `EventBus`, and initial config.
    #[must_use]
    pub fn new(db: &Database, event_bus: EventBus, quiet_config: QuietHoursConfig) -> Self {
        Self {
            repo: SignalRepository::new(db.clone()),
            cal_repo: CalendarRepository::new(db.clone()),
            event_bus,
            quiet_cfg: Arc::new(RwLock::new(quiet_config)),
            custom_timestamps: Arc::new(Mutex::new(Vec::new())),
        }
    }

    /// Returns a snapshot of the active [`QuietHoursConfig`].
    #[must_use]
    pub fn quiet_config(&self) -> QuietHoursConfig {
        self.quiet_cfg.read().map(|g| g.clone()).unwrap_or_default()
    }

    /// Updates [`QuietHoursConfig`] in memory for subsequent rule/suppression checks.
    pub fn update_quiet_config(&self, next: QuietHoursConfig) {
        if let Ok(mut g) = self.quiet_cfg.write() {
            *g = next;
        }
    }

    /// Serializes [`QuietHoursConfig`] to JSON for `app_state` persistence.
    pub fn serialize_quiet_config(cfg: &QuietHoursConfig) -> Result<String, SignalError> {
        serde_json::to_string(cfg).map_err(|e| SignalError::InvalidInput(e.to_string()))
    }

    /// Deserializes [`QuietHoursConfig`] from `app_state` JSON.
    pub fn deserialize_quiet_config(raw: &str) -> Result<QuietHoursConfig, SignalError> {
        serde_json::from_str(raw).map_err(|e| SignalError::InvalidInput(e.to_string()))
    }

    /// Evaluates whether a signal of `severity` should suppress toast/pulse UI right now.
    #[must_use]
    pub fn is_suppressed_at(
        &self,
        severity: SignalSeverity,
        rule: &SignalRule,
        now_local: chrono::NaiveTime,
    ) -> bool {
        if severity < SignalSeverity::Urgent {
            return true;
        }
        if severity == SignalSeverity::Critical {
            return false;
        }
        let cfg = self.quiet_config();
        if !cfg.is_quiet_at(now_local) {
            return false;
        }
        !rule.quiet_hours_bypass
    }

    /// Ingests a signal, enforcing per-kind enablement, `min_severity`, open `dedup_key` coalescing,
    /// severity escalation (including waking `Acknowledged` and `Critical` `Snoozed`), and scoped cooldowns.
    pub async fn emit_or_update(
        &self,
        draft: SignalDraft,
        actor: &str,
        active_pad: Option<(PersonaId, f32, f32)>,
    ) -> Result<EmitOutcome, SignalError> {
        self.emit_or_update_at(draft, actor, active_pad, Utc::now())
            .await
    }

    /// Deterministic-timestamp variant of [`SignalService::emit_or_update`].
    pub async fn emit_or_update_at(
        &self,
        draft: SignalDraft,
        actor: &str,
        active_pad: Option<(PersonaId, f32, f32)>,
        now: DateTime<Utc>,
    ) -> Result<EmitOutcome, SignalError> {
        self.emit_or_update_tracked(draft, actor, active_pad, now, None)
            .await
            .map(|(outcome, _)| outcome)
    }

    pub(crate) async fn emit_or_update_tracked(
        &self,
        draft: SignalDraft,
        actor: &str,
        active_pad: Option<(PersonaId, f32, f32)>,
        now: DateTime<Utc>,
        dismiss_cache: Option<&mut HashMap<&'static str, f32>>,
    ) -> Result<(EmitOutcome, bool), SignalError> {
        let kind_key = draft.kind.kind_key();
        let rule = self.repo.load_or_default_rule(kind_key).await?;
        if !rule.enabled || draft.severity < rule.min_severity {
            return Ok((
                EmitOutcome {
                    signal: None,
                    should_toast: false,
                },
                false,
            ));
        }

        let dismiss_ratio = match dismiss_cache {
            Some(cache) => self.cached_dismiss_ratio(cache, kind_key).await,
            None => self.repo.dismiss_ratio(kind_key).await.unwrap_or(0.0),
        };
        let title = clamp_chars(draft.title.trim(), 80);
        let summary = clamp_chars(draft.summary.trim(), 240);

        if let Some(mut open) = self
            .repo
            .find_open_by_scope_and_dedup_key(draft.scope, &draft.dedup_key)
            .await?
        {
            let new_expires = draft.expires_at.or(open.expires_at);
            let escalated = draft.severity > open.severity;
            let new_salience = score_signal_salience(
                open.scope,
                &draft.kind,
                draft.severity.max(open.severity),
                open.created_at,
                now,
                dismiss_ratio,
                active_pad,
            );
            let content_changed = open.kind != draft.kind
                || open.title != title
                || open.summary != summary
                || new_expires != open.expires_at;
            let salience_changed = (new_salience.value() - open.salience.value()).abs() >= 0.01;
            if !escalated && !content_changed && !salience_changed {
                return Ok((
                    EmitOutcome {
                        signal: Some(open),
                        should_toast: false,
                    },
                    false,
                ));
            }

            open.kind = draft.kind;
            open.title = title;
            open.summary = summary;
            open.expires_at = new_expires;
            open.salience = new_salience;

            let should_toast = if escalated {
                let (from, _) = validate_and_apply_transition(
                    &mut open,
                    TransitionAction::Escalate {
                        new_severity: draft.severity,
                    },
                    now,
                )?;
                self.repo
                    .transition_signal_tx(&open, from, actor, "escalated severity")
                    .await?;
                open.state == SignalState::Active
                    && !self.is_suppressed_at(open.severity, &rule, Local::now().time())
            } else {
                open.updated_at = now;
                self.repo.update_open_signal(&open).await?;
                false
            };

            self.event_bus
                .publish(DomainEvent::SignalUpdated { signal_id: open.id });
            return Ok((
                EmitOutcome {
                    signal: Some(open),
                    should_toast,
                },
                true,
            ));
        }

        if self
            .is_suppressed_by_history(&draft, kind_key, rule.cooldown_secs, now)
            .await?
        {
            return Ok((
                EmitOutcome {
                    signal: None,
                    should_toast: false,
                },
                false,
            ));
        }

        let salience = score_signal_salience(
            draft.scope,
            &draft.kind,
            draft.severity,
            now,
            now,
            dismiss_ratio,
            active_pad,
        );
        let is_emotion_shift = matches!(draft.kind, SignalKind::EmotionShift { .. });
        let signal = Signal {
            id: SignalId::new(),
            scope: draft.scope,
            kind: draft.kind,
            severity: draft.severity,
            state: SignalState::Active,
            salience,
            dedup_key: draft.dedup_key,
            title,
            summary,
            source_ref: draft.source_ref,
            created_at: now,
            updated_at: now,
            expires_at: draft.expires_at,
            escalation_count: 0,
            inject_into_context: if is_emotion_shift {
                false
            } else {
                draft.inject_override.unwrap_or(rule.inject_into_context)
            },
        };
        self.repo
            .insert_signal_tx(&signal, actor, "signal emitted")
            .await?;
        self.event_bus.publish(DomainEvent::SignalUpdated {
            signal_id: signal.id,
        });

        let should_toast = !self.is_suppressed_at(signal.severity, &rule, Local::now().time());
        Ok((
            EmitOutcome {
                signal: Some(signal),
                should_toast,
            },
            true,
        ))
    }

    async fn is_suppressed_by_history(
        &self,
        draft: &SignalDraft,
        kind_key: &str,
        cooldown_secs: i64,
        now: DateTime<Utc>,
    ) -> Result<bool, SignalError> {
        if is_entity_dedup_kind(kind_key) {
            if let Some(term) = self
                .repo
                .latest_terminal_for_scope_and_dedup(draft.scope, &draft.dedup_key)
                .await?
            {
                if matches!(term.state, SignalState::Dismissed { .. })
                    && same_dismissed_instance(&term.kind, &draft.kind)
                {
                    return Ok(true);
                }
                if draft.severity != SignalSeverity::Critical
                    && cooldown_secs > 0
                    && now.signed_duration_since(term.updated_at).num_seconds() < cooldown_secs
                {
                    return Ok(true);
                }
            }
            return Ok(false);
        }

        if draft.severity != SignalSeverity::Critical
            && cooldown_secs > 0
            && let Some(last_term) = self
                .repo
                .last_terminal_for_scope_and_kind(draft.scope, kind_key)
                .await?
            && now.signed_duration_since(last_term).num_seconds() < cooldown_secs
        {
            return Ok(true);
        }
        Ok(false)
    }

    /// Creates a rate-limited `Custom` signal (e.g., from a Rig agent tool).
    pub async fn create_custom(
        &self,
        scope: SignalScope,
        title: String,
        summary: String,
        severity: SignalSeverity,
        expires_in_minutes: Option<i64>,
        actor: &str,
    ) -> Result<EmitOutcome, SignalError> {
        if title.trim().is_empty() {
            return Err(SignalError::InvalidInput(
                "custom signal title must not be empty".to_owned(),
            ));
        }
        let now = Utc::now();
        {
            let mut times = self.custom_timestamps.lock().map_err(|_| {
                SignalError::InvalidInput("custom rate-limiter lock poisoned".to_owned())
            })?;
            times.retain(|t| {
                now.signed_duration_since(*t).num_seconds() < CUSTOM_RATE_LIMIT_WINDOW_SECS
            });
            if times.len() >= CUSTOM_RATE_LIMIT_MAX {
                return Err(SignalError::RateLimited(format!(
                    "max {CUSTOM_RATE_LIMIT_MAX} custom signals per {}m",
                    CUSTOM_RATE_LIMIT_WINDOW_SECS / 60
                )));
            }
            times.push(now);
        }

        let expires_at = expires_in_minutes.and_then(|m| {
            TimeDelta::try_minutes(m.clamp(1, 525_600)).map(|delta| {
                now.checked_add_signed(delta)
                    .unwrap_or(DateTime::<Utc>::MAX_UTC)
            })
        });
        let draft = SignalDraft {
            scope,
            kind: SignalKind::Custom {
                category: "agent".to_owned(),
                metadata_json: serde_json::json!({ "actor": actor }),
            },
            severity,
            dedup_key: format!("custom:{}:{}", scope.scope_key(), uuid::Uuid::now_v7()),
            title,
            summary,
            source_ref: SourceRef::None,
            expires_at,
            inject_override: Some(true),
        };
        self.emit_or_update(draft, actor, None).await
    }

    /// Applies an explicit lifecycle action (`Acknowledge`, `Snooze`, `Resolve`, `Dismiss`) atomically.
    pub async fn transition(
        &self,
        signal_id: SignalId,
        action: TransitionAction,
        actor: &str,
        reason: &str,
    ) -> Result<Signal, SignalError> {
        let mut signal = self
            .repo
            .get_signal(signal_id)
            .await?
            .ok_or(SignalError::NotFound(signal_id))?;
        let (from, _) = validate_and_apply_transition(&mut signal, action, Utc::now())?;
        self.repo
            .transition_signal_tx(&signal, from, actor, reason)
            .await?;
        self.event_bus.publish(DomainEvent::SignalUpdated {
            signal_id: signal.id,
        });
        Ok(signal)
    }

    /// Fetches a single signal by ID without changing its state.
    pub async fn get_signal(&self, id: SignalId) -> Result<Option<Signal>, SignalError> {
        Ok(self.repo.get_signal(id).await?)
    }

    /// Lists signals visible to `persona_id` (`Global | Persona(persona_id)`), strictly isolated per persona.
    pub async fn list_for_persona(
        &self,
        persona_id: PersonaId,
        include_terminal: bool,
    ) -> Result<Vec<Signal>, SignalError> {
        Ok(self
            .repo
            .list_for_scope(Some(persona_id), include_terminal)
            .await?)
    }

    /// Lists immutable audit trail entries for `signal_id`.
    pub async fn list_events(&self, signal_id: SignalId) -> Result<Vec<SignalEvent>, SignalError> {
        Ok(self.repo.list_events(signal_id).await?)
    }

    /// Lists effective rules across all 10 signal kinds (merging stored overrides with defaults).
    pub async fn list_rules_with_defaults(&self) -> Result<Vec<SignalRule>, SignalError> {
        let mut existing = self.repo.list_rules().await?;
        let kinds = [
            "calendar_upcoming",
            "task_overdue",
            "routine_due",
            "library_new_files",
            "emotion_shift",
            "memory_consolidation",
            "verification_discrepancy",
            "agent_action_required",
            "engine_health",
            "custom",
        ];
        for k in kinds {
            if !existing.iter().any(|r| r.kind_key == k) {
                existing.push(SignalRule::default_for_kind(k));
            }
        }
        existing.sort_by(|a, b| a.kind_key.cmp(&b.kind_key));
        Ok(existing)
    }

    /// Persists a user-configured per-kind rule (`emotion_shift` is permanently barred from context injection).
    pub async fn upsert_rule(&self, rule: &SignalRule) -> Result<(), SignalError> {
        let mut sanitized = rule.clone();
        if sanitized.kind_key == "emotion_shift" {
            sanitized.inject_into_context = false;
        }
        Ok(self.repo.upsert_rule(&sanitized).await?)
    }
}

fn clamp_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        return s.to_owned();
    }
    let mut out: String = s.chars().take(max_chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}
