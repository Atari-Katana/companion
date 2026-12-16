//! Rig tools for listing, acknowledging, snoozing, resolving, and creating Signals (§4.14E).
//!
//! 1. Responsibility: Exposes the 5 Signal tools strictly scoped to the active `PersonaId` (plus `Global`).
//! 2. Why it exists: Allows agents to inspect and act on operational/persona alerts cleanly via `SignalService`.
//! 3. Architectural boundaries: Service tool adapters over `SignalService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `chrono`, `companion-{core,signals}`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeDelta, Utc};
use companion_core::{PersonaId, Signal, SignalId, SignalScope, SignalSeverity, SignalState};
use companion_signals::{SignalError, SignalService, TransitionAction};
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

async fn transition_signal(
    signals: &SignalService,
    persona_id: Option<PersonaId>,
    raw_id: &str,
    action: TransitionAction,
    reason: &str,
) -> Result<SignalTransitionOutput, ToolExecutionError> {
    let id = raw_id
        .trim()
        .parse::<SignalId>()
        .map_err(|_| ToolExecutionError::invalid_args("invalid signal_id UUID"))?;
    if let Some(pid) = persona_id {
        let signal = signals
            .get_signal(id)
            .await
            .map_err(map_signal_error)?
            .ok_or_else(|| ToolExecutionError::not_found(format!("signal `{id}` not found")))?;
        match signal.scope {
            SignalScope::Global => {}
            SignalScope::Persona(owner) if owner == pid => {}
            SignalScope::Persona(_) => {
                return Err(ToolExecutionError::permission_denied(format!(
                    "signal `{id}` belongs to another persona and cannot be modified"
                )));
            }
        }
    }
    let updated = signals
        .transition(id, action, "agent:rig", reason)
        .await
        .map_err(map_signal_error)?;
    Ok(SignalTransitionOutput {
        id: updated.id.to_string(),
        state: updated.state.state_kind().to_owned(),
    })
}

fn parse_severity(raw: &str, field: &str) -> Result<SignalSeverity, ToolExecutionError> {
    let norm = raw.trim().to_ascii_lowercase();
    SignalSeverity::from_label(&norm)
        .ok_or_else(|| ToolExecutionError::invalid_args(format!("unsupported {field} `{raw}`")))
}

fn map_signal_error(err: SignalError) -> ToolExecutionError {
    match err {
        SignalError::InvalidInput(_) | SignalError::InvalidTransition { .. } => {
            ToolExecutionError::invalid_args(err.to_string())
        }
        SignalError::NotFound(_) => ToolExecutionError::not_found(err.to_string()),
        SignalError::RateLimited(_) => ToolExecutionError::rate_limited(err.to_string()),
        SignalError::Storage(_) => ToolExecutionError::other(err.to_string()),
    }
}

/// Arguments for `signals_list_active`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SignalsListArgs {
    /// Optional scope filter: `all` (default: global + active persona), `global`, or `persona`.
    #[serde(default)]
    pub scope: Option<String>,
    /// Optional minimum severity: `ambient`, `advisory`, `actionable`, `urgent`, or `critical`.
    #[serde(default)]
    pub min_severity: Option<String>,
    /// Maximum returned items (clamped 1..=25; default 10).
    #[serde(default = "default_signal_limit")]
    pub limit: usize,
}

const fn default_signal_limit() -> usize {
    10
}

/// Serialized active signal returned to Rig agent.
#[derive(Debug, Serialize)]
pub struct SignalItemOutput {
    /// Signal UUID.
    pub id: String,
    /// Scope (`global` or `persona:<uuid>`).
    pub scope: String,
    /// Kind key.
    pub kind: String,
    /// Severity label.
    pub severity: String,
    /// Salience `[0.0, 1.0]`.
    pub salience: f32,
    /// Concise title.
    pub title: String,
    /// Summary text.
    pub summary: String,
}

/// Rig tool listing active Signals visible to the active persona.
#[derive(Clone)]
pub struct SignalsListActiveTool {
    persona_id: PersonaId,
    signals: SignalService,
}

impl SignalsListActiveTool {
    /// Creates a new persona-scoped active signals listing tool.
    #[must_use]
    pub const fn new(persona_id: PersonaId, signals: SignalService) -> Self {
        Self {
            persona_id,
            signals,
        }
    }
}

impl Tool for SignalsListActiveTool {
    const NAME: &'static str = "signals_list_active";
    type Args = SignalsListArgs;
    type Output = Vec<SignalItemOutput>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List currently active Signals visible to the active persona, sorted by salience."
            .to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let min_sev = match args.min_severity.as_deref() {
            None => SignalSeverity::Ambient,
            Some(raw) => parse_severity(raw, "min_severity")?,
        };
        let scope_mode = match args.scope.as_deref() {
            None => "all".to_owned(),
            Some(raw) => {
                let norm = raw.trim().to_ascii_lowercase();
                match norm.as_str() {
                    "all" | "global" | "persona" => norm,
                    _ => {
                        return Err(ToolExecutionError::invalid_args(format!(
                            "unsupported scope `{raw}`; expected all, global, or persona"
                        )));
                    }
                }
            }
        };
        let all = self
            .signals
            .list_for_persona(self.persona_id, false)
            .await
            .map_err(map_signal_error)?;

        let out = all
            .into_iter()
            .filter(|b| b.state == SignalState::Active && b.severity >= min_sev)
            .filter(|b| match scope_mode.as_str() {
                "global" => matches!(b.scope, SignalScope::Global),
                "persona" => matches!(b.scope, SignalScope::Persona(id) if id == self.persona_id),
                _ => true,
            })
            .take(args.limit.clamp(1, 25))
            .map(|b| SignalItemOutput {
                id: b.id.to_string(),
                scope: b.scope.scope_key(),
                kind: b.kind.kind_key().to_owned(),
                severity: b.severity.label().to_owned(),
                salience: b.salience.value(),
                title: b.title,
                summary: b.summary,
            })
            .collect();
        Ok(out)
    }
}

/// Arguments for `signals_acknowledge`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SignalsAckArgs {
    /// UUID of the active signal to acknowledge.
    pub signal_id: String,
    /// Optional audit note explaining acknowledgement.
    #[serde(default)]
    pub note: Option<String>,
}

/// Transition confirmation output.
#[derive(Debug, Serialize)]
pub struct SignalTransitionOutput {
    /// Target signal UUID.
    pub id: String,
    /// Updated lifecycle state.
    pub state: String,
}

/// Rig tool acknowledging an active Signal.
#[derive(Clone)]
pub struct SignalsAcknowledgeTool {
    persona_id: Option<PersonaId>,
    signals: SignalService,
}

/// Rig tool snoozing an active Signal.
#[derive(Clone)]
pub struct SignalsSnoozeTool {
    persona_id: Option<PersonaId>,
    signals: SignalService,
}

/// Rig tool transitioning an open Signal to terminal `Resolved`.
#[derive(Clone)]
pub struct SignalsResolveTool {
    persona_id: Option<PersonaId>,
    signals: SignalService,
}

macro_rules! impl_signal_transition_tool {
    ($struct:ty, $name:literal, $args:ty, $desc:literal, |$this:ident, $arg:ident| $body:block) => {
        impl $struct {
            /// Creates a new transition tool.
            #[must_use]
            pub const fn new(signals: SignalService) -> Self {
                Self {
                    persona_id: None,
                    signals,
                }
            }

            /// Creates a transition tool scoped strictly to `persona_id` (plus `Global`).
            #[must_use]
            pub const fn with_persona(persona_id: PersonaId, signals: SignalService) -> Self {
                Self {
                    persona_id: Some(persona_id),
                    signals,
                }
            }
        }

        impl Tool for $struct {
            const NAME: &'static str = $name;
            type Args = $args;
            type Output = SignalTransitionOutput;
            type Error = ToolExecutionError;

            fn description(&self) -> String {
                $desc.to_owned()
            }
            fn parameters(&self) -> serde_json::Value {
                args_schema::<Self::Args>()
            }
            async fn call(
                &self,
                _cx: &mut ToolContext,
                args: Self::Args,
            ) -> Result<Self::Output, Self::Error> {
                let $this = self;
                let $arg = args;
                $body
            }
        }
    };
}

impl_signal_transition_tool!(
    SignalsAcknowledgeTool,
    "signals_acknowledge",
    SignalsAckArgs,
    "Mark an active Signal as acknowledged with an optional audit note.",
    |this, args| {
        let reason = args
            .note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agent acknowledged");
        transition_signal(
            &this.signals,
            this.persona_id,
            &args.signal_id,
            TransitionAction::Acknowledge,
            reason,
        )
        .await
    }
);

/// Arguments for `signals_snooze`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SignalsSnoozeArgs {
    /// UUID of the active signal to snooze.
    pub signal_id: String,
    /// Snooze duration in minutes (`>= 1`).
    pub duration_minutes: i64,
}

impl_signal_transition_tool!(
    SignalsSnoozeTool,
    "signals_snooze",
    SignalsSnoozeArgs,
    "Snooze an active Signal for `duration_minutes` minutes.",
    |this, args| {
        let delta = TimeDelta::try_minutes(args.duration_minutes.clamp(1, 7 * 24 * 60))
            .filter(|_| args.duration_minutes >= 1)
            .ok_or_else(|| ToolExecutionError::invalid_args("duration_minutes must be >= 1"))?;
        let until = Utc::now()
            .checked_add_signed(delta)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        let reason = format!("snoozed {}m via Rig tool", args.duration_minutes);
        transition_signal(
            &this.signals,
            this.persona_id,
            &args.signal_id,
            TransitionAction::Snooze { until },
            &reason,
        )
        .await
    }
);

/// Arguments for `signals_resolve`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SignalsResolveArgs {
    /// UUID of the open signal to resolve.
    pub signal_id: String,
    /// Optional resolution summary recorded on the audit log.
    #[serde(default)]
    pub resolution_note: Option<String>,
}

impl_signal_transition_tool!(
    SignalsResolveTool,
    "signals_resolve",
    SignalsResolveArgs,
    "Resolve an open Signal once its underlying action is completed.",
    |this, args| {
        let note = args
            .resolution_note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        let reason = note
            .clone()
            .unwrap_or_else(|| "resolved via Rig tool".to_owned());
        transition_signal(
            &this.signals,
            this.persona_id,
            &args.signal_id,
            TransitionAction::Resolve { note },
            &reason,
        )
        .await
    }
);

/// Arguments for `signals_create`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct SignalsCreateArgs {
    /// Short signal title (`<= 80` chars).
    pub title: String,
    /// Summary message (`<= 240` chars).
    pub summary: String,
    /// Severity: `ambient`, `advisory`, `actionable`, `urgent`, or `critical`.
    #[serde(default)]
    pub severity: Option<String>,
    /// Optional automatic expiration in minutes (`>= 1`).
    #[serde(default)]
    pub expires_in_minutes: Option<i64>,
}

/// Output returned after creating a rate-limited custom Signal.
#[derive(Debug, Serialize)]
pub struct SignalsCreateOutput {
    /// Created signal UUID (or empty if suppressed by rule).
    pub id: Option<String>,
    /// Effective status.
    pub created: bool,
}

/// Rig tool creating a rate-limited persona-scoped custom Signal.
#[derive(Clone)]
pub struct SignalsCreateTool {
    persona_id: PersonaId,
    signals: SignalService,
    toast_sink: Option<Arc<Mutex<Vec<Signal>>>>,
}

impl SignalsCreateTool {
    /// Creates a new custom signal creation tool bound to `persona_id`.
    #[must_use]
    pub const fn new(persona_id: PersonaId, signals: SignalService) -> Self {
        Self {
            persona_id,
            signals,
            toast_sink: None,
        }
    }

    /// Creates a custom signal tool that records toast-eligible signals into `toast_sink`.
    #[must_use]
    pub fn with_toast_sink(
        persona_id: PersonaId,
        signals: SignalService,
        toast_sink: Arc<Mutex<Vec<Signal>>>,
    ) -> Self {
        Self {
            persona_id,
            signals,
            toast_sink: Some(toast_sink),
        }
    }
}

impl Tool for SignalsCreateTool {
    const NAME: &'static str = "signals_create";
    type Args = SignalsCreateArgs;
    type Output = SignalsCreateOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Create a rate-limited custom Signal scoped to the active persona.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let (title, summary) = (args.title.trim(), args.summary.trim());
        if title.is_empty() || summary.is_empty() {
            let field = if title.is_empty() { "title" } else { "summary" };
            return Err(ToolExecutionError::invalid_args(format!(
                "{field} must not be empty"
            )));
        }
        if args
            .expires_in_minutes
            .is_some_and(|m| !(1..=525_600).contains(&m))
        {
            return Err(ToolExecutionError::invalid_args(
                "expires_in_minutes must be between 1 and 525600",
            ));
        }
        let sev = match args.severity.as_deref() {
            None => SignalSeverity::Advisory,
            Some(raw) => parse_severity(raw, "severity")?,
        };
        let out = self
            .signals
            .create_custom(
                SignalScope::Persona(self.persona_id),
                title.to_owned(),
                summary.to_owned(),
                sev,
                args.expires_in_minutes,
                "agent:signals_create",
            )
            .await
            .map_err(map_signal_error)?;

        let id = out.signal.as_ref().map(|b| b.id.to_string());
        let created = out.signal.is_some();
        if out.should_toast
            && let Some(signal) = out.signal
            && let Some(ref sink) = self.toast_sink
            && let Ok(mut guard) = sink.lock()
        {
            guard.push(signal);
        }

        Ok(SignalsCreateOutput { id, created })
    }
}
