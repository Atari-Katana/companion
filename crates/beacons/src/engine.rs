//! Core Attention Beacons anti-fatigue engine, Quiet Hours gate, startup reconciliation, and context formatter.
//!
//! 1. Responsibility: Deduplicates beacons, enforces cooldowns/rate limits, evaluates ticks, and formats `[ACTIVE ATTENTION BEACONS]`.
//! 2. Why it exists: Centralizes proactive signaling without flooding the user or leaking persona state.
//! 3. Architectural boundaries: Service layer orchestrating `BeaconRepository`, `CalendarRepository`, and `EventBus`.
//! 4. Dependencies: `chrono`, `companion-{core,storage}`, `tokio`, `tracing`, `crate::{error,lifecycle,salience}`.
//! 5. Relationships: Triggered by `BeaconEvaluatorSubscriber`, `producers`, UI commands, and Rig beacon tools.

use std::sync::{Arc, Mutex, RwLock};

use chrono::{DateTime, Duration, Local, Utc};
use companion_core::{
    Beacon, BeaconEvent, BeaconId, BeaconKind, BeaconRule, BeaconScope, BeaconSeverity,
    BeaconState, DomainEvent, EventBus, PersonaId, QuietHoursConfig, SourceRef,
};
use companion_storage::{BeaconRepository, CalendarRepository, Database};

use crate::error::BeaconError;
use crate::lifecycle::{TransitionAction, validate_and_apply_transition};
use crate::salience::{SalienceInput, compute_salience};

const CUSTOM_RATE_LIMIT_MAX: usize = 5;
const CUSTOM_RATE_LIMIT_WINDOW_SECS: i64 = 600;

/// Unpersisted candidate draft fed into [`BeaconService::emit_or_update`].
#[derive(Debug, Clone)]
pub struct BeaconDraft {
    /// Scope ownership (`Global` or `Persona(id)`).
    pub scope: BeaconScope,
    /// Structured kind payload.
    pub kind: BeaconKind,
    /// Severity tier.
    pub severity: BeaconSeverity,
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
    /// Optional override for `inject_into_context` (uses `BeaconRule` default when `None`).
    pub inject_override: Option<bool>,
}

/// Outcome returned by [`BeaconService::emit_or_update`].
#[derive(Debug, Clone)]
pub struct EmitOutcome {
    /// Persisted/updated beacon (`None` if disabled by rule, below `min_severity`, or inside cooldown window).
    pub beacon: Option<Beacon>,
    /// Whether this signal should display a transient `Urgent`/`Critical` toast immediately.
    pub should_toast: bool,
}

/// Report returned by [`BeaconService::evaluate_tick`].
#[derive(Debug, Clone, Default)]
pub struct TickEvaluationSummary {
    /// Count of beacons whose state changed or escalated.
    pub changed_count: usize,
    /// Non-suppressed `Urgent` or `Critical` beacons eligible for transient toast display.
    pub toast_candidates: Vec<Beacon>,
}

/// Thread-safe Attention Beacons orchestrator.
#[derive(Clone)]
pub struct BeaconService {
    pub(crate) repo: BeaconRepository,
    pub(crate) cal_repo: CalendarRepository,
    pub(crate) event_bus: EventBus,
    pub(crate) quiet_cfg: Arc<RwLock<QuietHoursConfig>>,
    custom_timestamps: Arc<Mutex<Vec<DateTime<Utc>>>>,
}

impl BeaconService {
    /// Builds a [`BeaconService`] backed by SQLite repositories, `EventBus`, and initial config.
    #[must_use]
    pub fn new(db: &Database, event_bus: EventBus, quiet_config: QuietHoursConfig) -> Self {
        Self {
            repo: BeaconRepository::new(db.clone()),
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

    /// Evaluates whether a beacon of `severity` should suppress toast/pulse UI right now.
    #[must_use]
    pub fn is_suppressed_at(
        &self,
        severity: BeaconSeverity,
        rule: &BeaconRule,
        now_local: chrono::NaiveTime,
    ) -> bool {
        if severity < BeaconSeverity::Urgent {
            return true;
        }
        if severity == BeaconSeverity::Critical {
            return false;
        }
        let cfg = self.quiet_config();
        if !cfg.is_quiet_at(now_local) {
            return false;
        }
        !rule.quiet_hours_bypass
    }

    /// Ingests a signal, enforcing per-kind enablement, `min_severity`, open `dedup_key` coalescing,
    /// severity escalation (including waking `Acknowledged`), and terminal cooldown windows.
    pub async fn emit_or_update(
        &self,
        draft: BeaconDraft,
        actor: &str,
        active_pad: Option<(PersonaId, f32, f32)>,
    ) -> Result<EmitOutcome, BeaconError> {
        let now = Utc::now();
        let kind_key = draft.kind.kind_key();
        let rule = self.repo.load_or_default_rule(kind_key).await?;
        if !rule.enabled || draft.severity < rule.min_severity {
            return Ok(EmitOutcome {
                beacon: None,
                should_toast: false,
            });
        }

        let dismiss_ratio = self.repo.dismiss_ratio(kind_key).await.unwrap_or(0.0);
        let title = clamp_chars(draft.title.trim(), 80);
        let summary = clamp_chars(draft.summary.trim(), 240);
        let pad_match = match (draft.scope, active_pad) {
            (BeaconScope::Persona(target), Some((pid, arousal, pleasure))) if target == pid => {
                Some((arousal, pleasure))
            }
            _ => None,
        };

        if let Some(mut open) = self.repo.find_open_by_dedup_key(&draft.dedup_key).await? {
            let old_sev = open.severity;
            let was_ack = matches!(open.state, BeaconState::Acknowledged { .. });
            open.kind = draft.kind;
            open.title = title;
            open.summary = summary;
            if draft.expires_at.is_some() {
                open.expires_at = draft.expires_at;
            }
            let escalated = draft.severity > old_sev;
            if escalated && was_ack {
                let (from, _) = validate_and_apply_transition(
                    &mut open,
                    TransitionAction::Escalate {
                        new_severity: draft.severity,
                    },
                    now,
                )?;
                open.salience = compute_salience(&SalienceInput {
                    scope: open.scope,
                    kind: &open.kind,
                    severity: open.severity,
                    created_at: open.created_at,
                    now,
                    dismiss_ratio,
                    persona_pad: pad_match,
                });
                self.repo
                    .transition_beacon_tx(&open, from, actor, "escalated severity")
                    .await?;
            } else {
                if escalated {
                    open.severity = draft.severity;
                    open.escalation_count = open.escalation_count.saturating_add(1);
                }
                open.updated_at = now;
                open.salience = compute_salience(&SalienceInput {
                    scope: open.scope,
                    kind: &open.kind,
                    severity: open.severity,
                    created_at: open.created_at,
                    now,
                    dismiss_ratio,
                    persona_pad: pad_match,
                });
                self.repo.update_open_beacon(&open).await?;
            }

            let should_toast = escalated
                && open.state == BeaconState::Active
                && !self.is_suppressed_at(open.severity, &rule, Local::now().time());
            self.event_bus
                .publish(DomainEvent::BeaconUpdated { beacon_id: open.id });
            return Ok(EmitOutcome {
                beacon: Some(open),
                should_toast,
            });
        }

        if draft.severity != BeaconSeverity::Critical
            && rule.cooldown_secs > 0
            && let Some(last_term) = self.repo.last_terminal_timestamp(kind_key).await?
            && now.signed_duration_since(last_term).num_seconds() < rule.cooldown_secs
        {
            return Ok(EmitOutcome {
                beacon: None,
                should_toast: false,
            });
        }

        let salience = compute_salience(&SalienceInput {
            scope: draft.scope,
            kind: &draft.kind,
            severity: draft.severity,
            created_at: now,
            now,
            dismiss_ratio,
            persona_pad: pad_match,
        });
        let beacon = Beacon {
            id: BeaconId::new(),
            scope: draft.scope,
            kind: draft.kind,
            severity: draft.severity,
            state: BeaconState::Active,
            salience,
            dedup_key: draft.dedup_key,
            title,
            summary,
            source_ref: draft.source_ref,
            created_at: now,
            updated_at: now,
            expires_at: draft.expires_at,
            escalation_count: 0,
            inject_into_context: draft.inject_override.unwrap_or(rule.inject_into_context),
        };
        self.repo
            .insert_beacon_tx(&beacon, actor, "beacon emitted")
            .await?;
        self.event_bus.publish(DomainEvent::BeaconUpdated {
            beacon_id: beacon.id,
        });

        let should_toast = !self.is_suppressed_at(beacon.severity, &rule, Local::now().time());
        Ok(EmitOutcome {
            beacon: Some(beacon),
            should_toast,
        })
    }

    /// Creates a rate-limited `Custom` beacon (e.g., from a Rig agent tool).
    pub async fn create_custom(
        &self,
        scope: BeaconScope,
        title: String,
        summary: String,
        severity: BeaconSeverity,
        expires_in_minutes: Option<i64>,
        actor: &str,
    ) -> Result<EmitOutcome, BeaconError> {
        if title.trim().is_empty() {
            return Err(BeaconError::InvalidInput(
                "custom beacon title must not be empty".to_owned(),
            ));
        }
        let now = Utc::now();
        {
            let mut times = self.custom_timestamps.lock().map_err(|_| {
                BeaconError::InvalidInput("custom rate-limiter lock poisoned".to_owned())
            })?;
            times.retain(|t| {
                now.signed_duration_since(*t).num_seconds() < CUSTOM_RATE_LIMIT_WINDOW_SECS
            });
            if times.len() >= CUSTOM_RATE_LIMIT_MAX {
                return Err(BeaconError::RateLimited(format!(
                    "max {CUSTOM_RATE_LIMIT_MAX} custom beacons per {}m",
                    CUSTOM_RATE_LIMIT_WINDOW_SECS / 60
                )));
            }
            times.push(now);
        }

        let expires_at = expires_in_minutes.map(|m| now + Duration::minutes(m.max(1)));
        let draft = BeaconDraft {
            scope,
            kind: BeaconKind::Custom {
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
        beacon_id: BeaconId,
        action: TransitionAction,
        actor: &str,
        reason: &str,
    ) -> Result<Beacon, BeaconError> {
        let mut beacon = self
            .repo
            .get_beacon(beacon_id)
            .await?
            .ok_or(BeaconError::NotFound(beacon_id))?;
        let (from, _) = validate_and_apply_transition(&mut beacon, action, Utc::now())?;
        self.repo
            .transition_beacon_tx(&beacon, from, actor, reason)
            .await?;
        self.event_bus.publish(DomainEvent::BeaconUpdated {
            beacon_id: beacon.id,
        });
        Ok(beacon)
    }

    /// Fetches a single beacon by ID without changing its state.
    pub async fn get_beacon(&self, id: BeaconId) -> Result<Option<Beacon>, BeaconError> {
        Ok(self.repo.get_beacon(id).await?)
    }

    /// Lists beacons visible to `persona_id` (`Global | Persona(persona_id)`), strictly isolated per persona.
    pub async fn list_for_persona(
        &self,
        persona_id: PersonaId,
        include_terminal: bool,
    ) -> Result<Vec<Beacon>, BeaconError> {
        Ok(self
            .repo
            .list_for_scope(Some(persona_id), include_terminal)
            .await?)
    }

    /// Lists immutable audit trail entries for `beacon_id`.
    pub async fn list_events(&self, beacon_id: BeaconId) -> Result<Vec<BeaconEvent>, BeaconError> {
        Ok(self.repo.list_events(beacon_id).await?)
    }

    /// Lists effective rules across all 10 beacon kinds (merging stored overrides with defaults).
    pub async fn list_rules_with_defaults(&self) -> Result<Vec<BeaconRule>, BeaconError> {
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
                existing.push(BeaconRule::default_for_kind(k));
            }
        }
        existing.sort_by(|a, b| a.kind_key.cmp(&b.kind_key));
        Ok(existing)
    }

    /// Persists a user-configured per-kind rule.
    pub async fn upsert_rule(&self, rule: &BeaconRule) -> Result<(), BeaconError> {
        Ok(self.repo.upsert_rule(rule).await?)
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
