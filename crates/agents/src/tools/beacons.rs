//! Rig tools for listing, acknowledging, snoozing, resolving, and creating Attention Beacons (§4.14E).
//!
//! 1. Responsibility: Exposes the 5 Attention Beacon tools strictly scoped to the active `PersonaId` (plus `Global`).
//! 2. Why it exists: Allows agents to inspect and act on operational/persona alerts cleanly via `BeaconService`.
//! 3. Architectural boundaries: Service tool adapters over `BeaconService`.
//! 4. Dependencies: `rig-core`, `schemars`, `serde`, `chrono`, `dreadnought-{core,beacons}`.
//! 5. Relationships: Registered by `crates/agents/src/runner.rs`.

use chrono::{Duration, Utc};
use dreadnought_beacons::{BeaconService, TransitionAction};
use dreadnought_core::{BeaconId, BeaconScope, BeaconSeverity, BeaconState, PersonaId};
use rig_core::tool::{Tool, ToolContext, ToolExecutionError, args_schema};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

fn parse_beacon_id(raw: &str) -> Result<BeaconId, ToolExecutionError> {
    raw.trim()
        .parse()
        .map_err(|_| ToolExecutionError::invalid_args("invalid beacon_id UUID"))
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
            Some(raw) => BeaconSeverity::from_label(raw).ok_or_else(|| {
                ToolExecutionError::invalid_args(format!("unsupported min_severity `{raw}`"))
            })?,
        };
        let scope_mode = args.scope.as_deref().unwrap_or("all").to_ascii_lowercase();
        let all = self
            .beacons
            .list_for_persona(self.persona_id, false)
            .await
            .map_err(ToolExecutionError::from_error)?;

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
    beacons: BeaconService,
}

impl BeaconsAcknowledgeTool {
    /// Creates a new acknowledge tool.
    #[must_use]
    pub const fn new(beacons: BeaconService) -> Self {
        Self { beacons }
    }
}

impl Tool for BeaconsAcknowledgeTool {
    const NAME: &'static str = "beacons_acknowledge";
    type Args = BeaconsAckArgs;
    type Output = BeaconTransitionOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Mark an active Attention Beacon as acknowledged with an optional audit note.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let id = parse_beacon_id(&args.beacon_id)?;
        let reason = args.note.unwrap_or_else(|| "agent acknowledged".to_owned());
        let updated = self
            .beacons
            .transition(id, TransitionAction::Acknowledge, "agent:rig", &reason)
            .await
            .map_err(ToolExecutionError::from_error)?;
        Ok(BeaconTransitionOutput {
            id: updated.id.to_string(),
            state: updated.state.state_kind().to_owned(),
        })
    }
}

/// Arguments for `beacons_snooze`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsSnoozeArgs {
    /// UUID of the active beacon to snooze.
    pub beacon_id: String,
    /// Snooze duration in minutes (`>= 1`).
    pub duration_minutes: i64,
}

/// Rig tool snoozing an active Attention Beacon.
#[derive(Clone)]
pub struct BeaconsSnoozeTool {
    beacons: BeaconService,
}

impl BeaconsSnoozeTool {
    /// Creates a new snooze tool.
    #[must_use]
    pub const fn new(beacons: BeaconService) -> Self {
        Self { beacons }
    }
}

impl Tool for BeaconsSnoozeTool {
    const NAME: &'static str = "beacons_snooze";
    type Args = BeaconsSnoozeArgs;
    type Output = BeaconTransitionOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Snooze an active Attention Beacon for `duration_minutes` minutes.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let id = parse_beacon_id(&args.beacon_id)?;
        if args.duration_minutes < 1 {
            return Err(ToolExecutionError::invalid_args(
                "duration_minutes must be >= 1",
            ));
        }
        let until = Utc::now() + Duration::minutes(args.duration_minutes.min(7 * 24 * 60));
        let updated = self
            .beacons
            .transition(
                id,
                TransitionAction::Snooze { until },
                "agent:rig",
                &format!("snoozed {}m via Rig tool", args.duration_minutes),
            )
            .await
            .map_err(ToolExecutionError::from_error)?;
        Ok(BeaconTransitionOutput {
            id: updated.id.to_string(),
            state: updated.state.state_kind().to_owned(),
        })
    }
}

/// Arguments for `beacons_resolve`.
#[derive(Debug, Deserialize, JsonSchema)]
pub struct BeaconsResolveArgs {
    /// UUID of the open beacon to resolve.
    pub beacon_id: String,
    /// Optional resolution summary recorded on the audit log.
    #[serde(default)]
    pub resolution_note: Option<String>,
}

/// Rig tool transitioning an open Attention Beacon to terminal `Resolved`.
#[derive(Clone)]
pub struct BeaconsResolveTool {
    beacons: BeaconService,
}

impl BeaconsResolveTool {
    /// Creates a new resolve tool.
    #[must_use]
    pub const fn new(beacons: BeaconService) -> Self {
        Self { beacons }
    }
}

impl Tool for BeaconsResolveTool {
    const NAME: &'static str = "beacons_resolve";
    type Args = BeaconsResolveArgs;
    type Output = BeaconTransitionOutput;
    type Error = ToolExecutionError;

    fn description(&self) -> String {
        "Resolve an open Attention Beacon once its underlying action is completed.".to_owned()
    }

    fn parameters(&self) -> serde_json::Value {
        args_schema::<Self::Args>()
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let id = parse_beacon_id(&args.beacon_id)?;
        let note = args.resolution_note;
        let reason = note
            .clone()
            .unwrap_or_else(|| "resolved via Rig tool".to_owned());
        let updated = self
            .beacons
            .transition(id, TransitionAction::Resolve { note }, "agent:rig", &reason)
            .await
            .map_err(ToolExecutionError::from_error)?;
        Ok(BeaconTransitionOutput {
            id: updated.id.to_string(),
            state: updated.state.state_kind().to_owned(),
        })
    }
}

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
}

impl BeaconsCreateTool {
    /// Creates a new custom beacon creation tool bound to `persona_id`.
    #[must_use]
    pub const fn new(persona_id: PersonaId, beacons: BeaconService) -> Self {
        Self {
            persona_id,
            beacons,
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
        let sev = match args.severity.as_deref() {
            None => BeaconSeverity::Advisory,
            Some(raw) => BeaconSeverity::from_label(raw).ok_or_else(|| {
                ToolExecutionError::invalid_args(format!("unsupported severity `{raw}`"))
            })?,
        };
        let out = self
            .beacons
            .create_custom(
                BeaconScope::Persona(self.persona_id),
                args.title,
                args.summary,
                sev,
                args.expires_in_minutes,
                "agent:beacons_create",
            )
            .await
            .map_err(ToolExecutionError::from_error)?;

        Ok(BeaconsCreateOutput {
            id: out.beacon.as_ref().map(|b| b.id.to_string()),
            created: out.beacon.is_some(),
        })
    }
}
