//! Rig tools for listing, acknowledging, snoozing, resolving, and creating Attention Beacons (§4.14E).
//!
//! 1. Responsibility: Exposes the 5 Attention Beacon tools strictly scoped to the active `PersonaId` (plus `Global`).
//! 2. Why it exists: Allows agents to inspect and act on operational/persona alerts cleanly via `BeaconService`.
//! 3. Architectural boundaries: Service tool adapters over `BeaconService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `chrono`, `companion-{core,beacons}`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

use std::sync::{Arc, Mutex};

use chrono::{DateTime, TimeDelta, Utc};
use companion_beacons::{BeaconError, BeaconService, TransitionAction};
use companion_core::{Beacon, BeaconId, BeaconScope, BeaconSeverity, BeaconState, PersonaId};
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

async fn transition_beacon(
    beacons: &BeaconService,
    persona_id: Option<PersonaId>,
    raw_id: &str,
    action: TransitionAction,
    reason: &str,
) -> Result<BeaconTransitionOutput, ToolExecutionError> {
    let id = raw_id
        .trim()
        .parse::<BeaconId>()
        .map_err(|_| ToolExecutionError::invalid_args("invalid beacon_id UUID"))?;
    if let Some(pid) = persona_id {
        let beacon = beacons
            .get_beacon(id)
            .await
            .map_err(map_beacon_error)?
            .ok_or_else(|| {
                ToolExecutionError::not_found(format!("attention beacon `{id}` not found"))
            })?;
        match beacon.scope {
            BeaconScope::Global => {}
            BeaconScope::Persona(owner) if owner == pid => {}
            BeaconScope::Persona(_) => {
                return Err(ToolExecutionError::permission_denied(format!(
                    "beacon `{id}` belongs to another persona and cannot be modified"
                )));
            }
        }
    }
    let updated = beacons
        .transition(id, action, "agent:rig", reason)
        .await
        .map_err(map_beacon_error)?;
    Ok(BeaconTransitionOutput {
        id: updated.id.to_string(),
        state: updated.state.state_kind().to_owned(),
    })
}

fn parse_severity(raw: &str, field: &str) -> Result<BeaconSeverity, ToolExecutionError> {
    let norm = raw.trim().to_ascii_lowercase();
    BeaconSeverity::from_label(&norm)
        .ok_or_else(|| ToolExecutionError::invalid_args(format!("unsupported {field} `{raw}`")))
}

fn map_beacon_error(err: BeaconError) -> ToolExecutionError {
    match err {
        BeaconError::InvalidInput(_) | BeaconError::InvalidTransition { .. } => {
            ToolExecutionError::invalid_args(err.to_string())
        }
        BeaconError::NotFound(_) => ToolExecutionError::not_found(err.to_string()),
        BeaconError::RateLimited(_) => ToolExecutionError::rate_limited(err.to_string()),
        BeaconError::Storage(_) => ToolExecutionError::other(err.to_string()),
    }
}

/// Arguments for `beacons_list_active`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsListArgs {
    /// Optional scope filter: `all` (default: global + active persona), `global`, or `persona`.
    #[serde(default)]
    pub scope: Option<String>,
    /// Optional minimum severity: `ambient`, `advisory`, `actionable`, `urgent`, or `critical`.
    #[serde(default)]
    pub min_severity: Option<String>,
    /// Maximum returned items (clamped 1..=25; default 10).
    #[serde(default = "default_beacon_limit")]
    pub limit: usize,
}

const fn default_beacon_limit() -> usize {
    10
}

/// Serialized active beacon returned to Rig agent.
#[derive(Debug, Serialize)]
pub struct BeaconItemOutput {
    /// Beacon UUID.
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

/// Rig tool listing active Attention Beacons visible to the active persona.
#[derive(Clone)]
pub struct BeaconsListActiveTool {
    persona_id: PersonaId,
    beacons: BeaconService,
}

impl BeaconsListActiveTool {
    /// Creates a new persona-scoped active beacons listing tool.
    #[must_use]
    pub const fn new(persona_id: PersonaId, beacons: BeaconService) -> Self {
        Self {
            persona_id,
            beacons,
        }
    }
}

impl Tool for BeaconsListActiveTool {
    const NAME: &'static str = "beacons_list_active";
    type Args = BeaconsListArgs;
    type Output = Vec<BeaconItemOutput>;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "List currently active Attention Beacons visible to the active persona, sorted by salience."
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
            None => BeaconSeverity::Ambient,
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
            .beacons
            .list_for_persona(self.persona_id, false)
            .await
            .map_err(map_beacon_error)?;

        let out = all
            .into_iter()
            .filter(|b| b.state == BeaconState::Active && b.severity >= min_sev)
            .filter(|b| match scope_mode.as_str() {
                "global" => matches!(b.scope, BeaconScope::Global),
                "persona" => matches!(b.scope, BeaconScope::Persona(id) if id == self.persona_id),
                _ => true,
            })
            .take(args.limit.clamp(1, 25))
            .map(|b| BeaconItemOutput {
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

/// Arguments for `beacons_acknowledge`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsAckArgs {
    /// UUID of the active beacon to acknowledge.
    pub beacon_id: String,
    /// Optional audit note explaining acknowledgement.
    #[serde(default)]
    pub note: Option<String>,
}

/// Transition confirmation output.
#[derive(Debug, Serialize)]
pub struct BeaconTransitionOutput {
    /// Target beacon UUID.
    pub id: String,
    /// Updated lifecycle state.
    pub state: String,
}

/// Rig tool acknowledging an active Attention Beacon.
#[derive(Clone)]
pub struct BeaconsAcknowledgeTool {
    persona_id: Option<PersonaId>,
    beacons: BeaconService,
}

/// Rig tool snoozing an active Attention Beacon.
#[derive(Clone)]
pub struct BeaconsSnoozeTool {
    persona_id: Option<PersonaId>,
    beacons: BeaconService,
}

/// Rig tool transitioning an open Attention Beacon to terminal `Resolved`.
#[derive(Clone)]
pub struct BeaconsResolveTool {
    persona_id: Option<PersonaId>,
    beacons: BeaconService,
}

macro_rules! impl_beacon_transition_tool {
    ($struct:ty, $name:literal, $args:ty, $desc:literal, |$this:ident, $arg:ident| $body:block) => {
        impl $struct {
            /// Creates a new transition tool.
            #[must_use]
            pub const fn new(beacons: BeaconService) -> Self {
                Self {
                    persona_id: None,
                    beacons,
                }
            }

            /// Creates a transition tool scoped strictly to `persona_id` (plus `Global`).
            #[must_use]
            pub const fn with_persona(persona_id: PersonaId, beacons: BeaconService) -> Self {
                Self {
                    persona_id: Some(persona_id),
                    beacons,
                }
            }
        }

        impl Tool for $struct {
            const NAME: &'static str = $name;
            type Args = $args;
            type Output = BeaconTransitionOutput;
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

impl_beacon_transition_tool!(
    BeaconsAcknowledgeTool,
    "beacons_acknowledge",
    BeaconsAckArgs,
    "Mark an active Attention Beacon as acknowledged with an optional audit note.",
    |this, args| {
        let reason = args
            .note
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("agent acknowledged");
        transition_beacon(
            &this.beacons,
            this.persona_id,
            &args.beacon_id,
            TransitionAction::Acknowledge,
            reason,
        )
        .await
    }
);

/// Arguments for `beacons_snooze`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsSnoozeArgs {
    /// UUID of the active beacon to snooze.
    pub beacon_id: String,
    /// Snooze duration in minutes (`>= 1`).
    pub duration_minutes: i64,
}

impl_beacon_transition_tool!(
    BeaconsSnoozeTool,
    "beacons_snooze",
    BeaconsSnoozeArgs,
    "Snooze an active Attention Beacon for `duration_minutes` minutes.",
    |this, args| {
        let delta = TimeDelta::try_minutes(args.duration_minutes.clamp(1, 7 * 24 * 60))
            .filter(|_| args.duration_minutes >= 1)
            .ok_or_else(|| ToolExecutionError::invalid_args("duration_minutes must be >= 1"))?;
        let until = Utc::now()
            .checked_add_signed(delta)
            .unwrap_or(DateTime::<Utc>::MAX_UTC);
        let reason = format!("snoozed {}m via Rig tool", args.duration_minutes);
        transition_beacon(
            &this.beacons,
            this.persona_id,
            &args.beacon_id,
            TransitionAction::Snooze { until },
            &reason,
        )
        .await
    }
);

/// Arguments for `beacons_resolve`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsResolveArgs {
    /// UUID of the open beacon to resolve.
    pub beacon_id: String,
    /// Optional resolution summary recorded on the audit log.
    #[serde(default)]
    pub resolution_note: Option<String>,
}

impl_beacon_transition_tool!(
    BeaconsResolveTool,
    "beacons_resolve",
    BeaconsResolveArgs,
    "Resolve an open Attention Beacon once its underlying action is completed.",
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
        transition_beacon(
            &this.beacons,
            this.persona_id,
            &args.beacon_id,
            TransitionAction::Resolve { note },
            &reason,
        )
        .await
    }
);

/// Arguments for `beacons_create`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsCreateArgs {
    /// Short beacon title (`<= 80` chars).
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

/// Output returned after creating a rate-limited custom Attention Beacon.
#[derive(Debug, Serialize)]
pub struct BeaconsCreateOutput {
    /// Created beacon UUID (or empty if suppressed by rule).
    pub id: Option<String>,
    /// Effective status.
    pub created: bool,
}

/// Rig tool creating a rate-limited persona-scoped custom Attention Beacon.
#[derive(Clone)]
pub struct BeaconsCreateTool {
    persona_id: PersonaId,
    beacons: BeaconService,
    toast_sink: Option<Arc<Mutex<Vec<Beacon>>>>,
}

impl BeaconsCreateTool {
    /// Creates a new custom beacon creation tool bound to `persona_id`.
    #[must_use]
    pub const fn new(persona_id: PersonaId, beacons: BeaconService) -> Self {
        Self {
            persona_id,
            beacons,
            toast_sink: None,
        }
    }

    /// Creates a custom beacon tool that records toast-eligible beacons into `toast_sink`.
    #[must_use]
    pub fn with_toast_sink(
        persona_id: PersonaId,
        beacons: BeaconService,
        toast_sink: Arc<Mutex<Vec<Beacon>>>,
    ) -> Self {
        Self {
            persona_id,
            beacons,
            toast_sink: Some(toast_sink),
        }
    }
}

impl Tool for BeaconsCreateTool {
    const NAME: &'static str = "beacons_create";
    type Args = BeaconsCreateArgs;
    type Output = BeaconsCreateOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Create a rate-limited custom Attention Beacon scoped to the active persona.".to_owned()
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
            None => BeaconSeverity::Advisory,
            Some(raw) => parse_severity(raw, "severity")?,
        };
        let out = self
            .beacons
            .create_custom(
                BeaconScope::Persona(self.persona_id),
                title.to_owned(),
                summary.to_owned(),
                sev,
                args.expires_in_minutes,
                "agent:beacons_create",
            )
            .await
            .map_err(map_beacon_error)?;

        let id = out.beacon.as_ref().map(|b| b.id.to_string());
        let created = out.beacon.is_some();
        if out.should_toast
            && let Some(beacon) = out.beacon
            && let Some(ref sink) = self.toast_sink
            && let Ok(mut guard) = sink.lock()
        {
            guard.push(beacon);
        }

        Ok(BeaconsCreateOutput { id, created })
    }
}
