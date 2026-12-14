//! Attention Beacons audit events, per-kind rules, and Quiet Hours / Focus Mode settings (§4.14).
//!
//! 1. Responsibility: Defines `BeaconEvent`, `BeaconRule`, and `QuietHoursConfig` + midnight-wrap evaluation.
//! 2. Why it exists: Keeps `crates/core/src/beacons.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Domain Core value types; zero UI or database coupling.
//! 4. Dependencies: `chrono`, `serde`, `crate::ids::BeaconId`, `crate::beacons::BeaconSeverity`.
//! 5. Relationships: Persisted by `BeaconRepository`, enforced by `BeaconService`, edited in `beacons/settings.rs`.

use chrono::{DateTime, NaiveTime, Utc};
use serde::{Deserialize, Serialize};

use crate::beacons::BeaconSeverity;
use crate::ids::BeaconId;

/// Immutable audit log entry persisted atomically with every state transition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeaconEvent {
    /// Unique event identifier.
    pub event_id: String,
    /// Parent beacon ID.
    pub beacon_id: BeaconId,
    /// Previous state kind (or `"created"` for initial creation).
    pub from_state: String,
    /// New state kind.
    pub to_state: String,
    /// Originating actor (`"system"`, `"user"`, `"agent:..."`, `"startup_reconcile"`).
    pub actor: String,
    /// Human-readable audit reason.
    pub reason: String,
    /// Transition timestamp (UTC).
    pub timestamp: DateTime<Utc>,
}

/// Per-kind rule configuration persisted in SQLite `beacon_rules`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BeaconRule {
    /// Canonical `BeaconKind::kind_key()`.
    pub kind_key: String,
    /// Whether signals of this kind are emitted.
    pub enabled: bool,
    /// Minimum severity threshold required to record.
    pub min_severity: BeaconSeverity,
    /// Cooldown window after terminal resolution/dismissal before re-emitting.
    pub cooldown_secs: i64,
    /// Whether `Urgent` beacons of this kind bypass Quiet Hours / Focus Mode.
    pub quiet_hours_bypass: bool,
    /// Default `inject_into_context` flag applied when creating beacons of this kind.
    pub inject_into_context: bool,
}

impl BeaconRule {
    /// Returns sensible default settings for any `kind_key`.
    #[must_use]
    pub fn default_for_kind(kind_key: &str) -> Self {
        let (cooldown_secs, quiet_hours_bypass, inject_into_context) = match kind_key {
            "calendar_upcoming" => (300, true, true),
            "task_overdue" => (1800, false, true),
            "routine_due" => (900, false, true),
            "library_new_files" => (600, false, true),
            "emotion_shift" => (900, false, false),
            "memory_consolidation" => (1800, false, false),
            "verification_discrepancy" => (60, true, true),
            "agent_action_required" => (60, true, true),
            "engine_health" => (120, true, true),
            _ => (60, false, true),
        };
        Self {
            kind_key: kind_key.to_owned(),
            enabled: true,
            min_severity: BeaconSeverity::Ambient,
            cooldown_secs,
            quiet_hours_bypass,
            inject_into_context,
        }
    }
}

/// Persistent TOML/UI Quiet Hours, Focus Mode, Reduced Motion & Context Injection config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct QuietHoursConfig {
    /// Whether daily scheduled Quiet Hours suppression is enabled.
    pub enabled: bool,
    /// Quiet Hours start hour (`0..=23`, local time).
    pub start_hour: u32,
    /// Quiet Hours start minute (`0..=59`).
    pub start_minute: u32,
    /// Quiet Hours end hour (`0..=23`, local time).
    pub end_hour: u32,
    /// Quiet Hours end minute (`0..=59`).
    pub end_minute: u32,
    /// Manual one-click Focus Mode override active in the UI.
    pub focus_mode: bool,
    /// Suppress subtle Beacon Rail visual pulse animations.
    pub reduced_motion: bool,
    /// Auto-collapse timeout in seconds for Urgent/Critical transient toasts.
    pub toast_timeout_secs: u64,
    /// Maximum top-ranked active beacons injected into `[ACTIVE ATTENTION BEACONS]`.
    pub context_top_n: usize,
    /// Minimum salience score required for prompt context injection.
    pub context_min_salience: f32,
}

impl Default for QuietHoursConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            start_hour: 22,
            start_minute: 0,
            end_hour: 7,
            end_minute: 0,
            focus_mode: false,
            reduced_motion: false,
            toast_timeout_secs: 8,
            context_top_n: 5,
            context_min_salience: 0.25,
        }
    }
}

impl QuietHoursConfig {
    /// Checks whether `local_time` falls within `[start, end)` (supports midnight wrap, e.g., `22:00..07:00`).
    #[must_use]
    pub fn is_quiet_at(&self, local_time: NaiveTime) -> bool {
        if self.focus_mode {
            return true;
        }
        if !self.enabled {
            return false;
        }
        let start = NaiveTime::from_hms_opt(self.start_hour.min(23), self.start_minute.min(59), 0)
            .unwrap_or_else(|| NaiveTime::from_hms_opt(22, 0, 0).expect("valid time"));
        let end = NaiveTime::from_hms_opt(self.end_hour.min(23), self.end_minute.min(59), 0)
            .unwrap_or_else(|| NaiveTime::from_hms_opt(7, 0, 0).expect("valid time"));

        if start == end {
            true
        } else if start < end {
            local_time >= start && local_time < end
        } else {
            local_time >= start || local_time < end
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quiet_hours_wrap_midnight() {
        let cfg = QuietHoursConfig {
            enabled: true,
            start_hour: 22,
            start_minute: 0,
            end_hour: 7,
            end_minute: 0,
            ..QuietHoursConfig::default()
        };
        assert!(cfg.is_quiet_at(NaiveTime::from_hms_opt(23, 30, 0).expect("time")));
        assert!(cfg.is_quiet_at(NaiveTime::from_hms_opt(6, 59, 0).expect("time")));
        assert!(!cfg.is_quiet_at(NaiveTime::from_hms_opt(7, 0, 0).expect("time")));
        assert!(!cfg.is_quiet_at(NaiveTime::from_hms_opt(14, 0, 0).expect("time")));
    }
}
