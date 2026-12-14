//! Startup reconciliation, 5-second heartbeat evaluation, and context prompt formatting for Beacons.
//!
//! 1. Responsibility: Implements `reconcile_startup`, `evaluate_tick`, and `format_context_block` on `BeaconService`.
//! 2. Why it exists: Keeps `crates/beacons/src/engine.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Service implementation module sharing `BeaconService` internals cleanly.
//! 4. Dependencies: `chrono`, `dreadnought-{core,storage}`, `crate::{engine,error,lifecycle}`.
//! 5. Relationships: Invoked at boot (`runtime.rs`), every 5s (`BeaconEvaluatorSubscriber`), and per turn (`turn_runner.rs`).

use chrono::{DateTime, Local, Utc};
use dreadnought_core::{
    BeaconKind, BeaconScope, BeaconSeverity, BeaconState, EventStatus, PersonaId, SourceRef,
    TaskPriority, TaskStatus,
};

use crate::engine::{BeaconDraft, BeaconService, TickEvaluationSummary};
use crate::error::BeaconError;
use crate::lifecycle::{TransitionAction, validate_and_apply_transition};

impl BeaconService {
    /// Reconciles overdue snoozes, expired TTLs, and beacons whose underlying SQLite tasks/events completed.
    pub async fn reconcile_startup(&self, now: DateTime<Utc>) -> Result<usize, BeaconError> {
        let open = self.repo.list_open_all().await?;
        let mut touched = 0_usize;

        for mut b in open {
            match b.kind {
                BeaconKind::TaskOverdue { task_id, .. } => {
                    let done_or_missing = match self.cal_repo.get_task(task_id).await? {
                        None => true,
                        Some(t) => matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled),
                    };
                    if done_or_missing {
                        let (from, _) = validate_and_apply_transition(
                            &mut b,
                            TransitionAction::Resolve {
                                note: Some("task completed or removed".to_owned()),
                            },
                            now,
                        )?;
                        self.repo
                            .transition_beacon_tx(
                                &b,
                                from,
                                "startup_reconcile",
                                "underlying task no longer open",
                            )
                            .await?;
                        touched += 1;
                        continue;
                    }
                }
                BeaconKind::CalendarUpcoming { event_id, .. } => {
                    let done_or_missing = match self.cal_repo.get_event(event_id).await? {
                        None => true,
                        Some(ev) => {
                            matches!(ev.status, EventStatus::Completed | EventStatus::Cancelled)
                        }
                    };
                    if done_or_missing {
                        let (from, _) = validate_and_apply_transition(
                            &mut b,
                            TransitionAction::Resolve {
                                note: Some("event completed or removed".to_owned()),
                            },
                            now,
                        )?;
                        self.repo
                            .transition_beacon_tx(
                                &b,
                                from,
                                "startup_reconcile",
                                "underlying event no longer active",
                            )
                            .await?;
                        touched += 1;
                        continue;
                    }
                }
                _ => {}
            }

            if matches!(b.state, BeaconState::Snoozed { until } if now >= until) {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::WakeFromSnooze, now)?;
                self.repo
                    .transition_beacon_tx(&b, from, "startup_reconcile", "snooze elapsed")
                    .await?;
                touched += 1;
            } else if b.expires_at.is_some_and(|exp| now >= exp)
                && matches!(
                    b.state,
                    BeaconState::Active | BeaconState::Acknowledged { .. }
                )
            {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::Expire, now)?;
                self.repo
                    .transition_beacon_tx(&b, from, "startup_reconcile", "TTL expired")
                    .await?;
                touched += 1;
            }
        }
        Ok(touched)
    }

    /// Periodic 5-second evaluator: wakes snoozes, expires stale items, escalates calendar/tasks, refreshes salience.
    pub async fn evaluate_tick(
        &self,
        now: DateTime<Utc>,
        active_pad: Option<(PersonaId, f32, f32)>,
    ) -> Result<TickEvaluationSummary, BeaconError> {
        let mut summary = TickEvaluationSummary::default();
        let now_local = Local::now().time();
        let open = self.repo.list_open_all().await?;

        for mut b in open {
            if matches!(b.state, BeaconState::Snoozed { until } if now >= until) {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::WakeFromSnooze, now)?;
                self.repo
                    .transition_beacon_tx(&b, from, "heartbeat", "snooze timer elapsed")
                    .await?;
                summary.changed_count += 1;
                let rule = self.repo.load_or_default_rule(b.kind.kind_key()).await?;
                if !self.is_suppressed_at(b.severity, &rule, now_local) {
                    summary.toast_candidates.push(b);
                }
                continue;
            }

            let expired_ttl = b.expires_at.is_some_and(|exp| now >= exp);
            let stale_low = matches!(
                b.severity,
                BeaconSeverity::Ambient | BeaconSeverity::Advisory
            ) && b.expires_at.is_none()
                && now.signed_duration_since(b.updated_at).num_minutes() >= 120;
            if (expired_ttl || stale_low)
                && matches!(
                    b.state,
                    BeaconState::Active | BeaconState::Acknowledged { .. }
                )
            {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::Expire, now)?;
                self.repo
                    .transition_beacon_tx(&b, from, "heartbeat", "auto-expired stale beacon")
                    .await?;
                summary.changed_count += 1;
            }
        }

        // Calendar escalation: 30m -> Advisory, 10m -> Actionable, <=2m -> Urgent
        let events = self.cal_repo.list_events().await?;
        for ev in events {
            if ev.status != EventStatus::Scheduled {
                continue;
            }
            let mins_until = ev.starts_at.signed_duration_since(now).num_minutes();
            if !(-5..=30).contains(&mins_until) {
                continue;
            }
            let severity = if mins_until <= 2 {
                BeaconSeverity::Urgent
            } else if mins_until <= 10 {
                BeaconSeverity::Actionable
            } else {
                BeaconSeverity::Advisory
            };
            let draft = BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::CalendarUpcoming {
                    event_id: ev.id,
                    starts_at: ev.starts_at,
                },
                severity,
                dedup_key: format!("calendar:event:{}", ev.id),
                title: format!("Upcoming: {}", ev.title),
                summary: if mins_until <= 0 {
                    format!("Event `{}` is starting now ({}).", ev.title, ev.timezone)
                } else {
                    format!(
                        "Event `{}` starts in {}m ({}).",
                        ev.title, mins_until, ev.timezone
                    )
                },
                source_ref: SourceRef::CalendarEvent(ev.id),
                expires_at: Some(ev.ends_at),
                inject_override: None,
            };
            let out = self.emit_or_update(draft, "heartbeat", active_pad).await?;
            if out.should_toast
                && let Some(b) = out.beacon
            {
                summary.changed_count += 1;
                summary.toast_candidates.push(b);
            }
        }

        // Task overdue evaluation
        let tasks = self.cal_repo.list_tasks().await?;
        for t in tasks {
            if matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled) {
                continue;
            }
            let Some(due) = t.due_at else {
                continue;
            };
            if due > now {
                continue;
            }
            let overdue_mins = now.signed_duration_since(due).num_minutes();
            let sev = if overdue_mins > 24 * 60
                && matches!(t.priority, TaskPriority::High | TaskPriority::Critical)
            {
                BeaconSeverity::Urgent
            } else {
                BeaconSeverity::Actionable
            };
            let draft = BeaconDraft {
                scope: BeaconScope::Global,
                kind: BeaconKind::TaskOverdue {
                    task_id: t.id,
                    due_at: due,
                },
                severity: sev,
                dedup_key: format!("task:overdue:{}", t.id),
                title: format!("Task overdue: {}", t.title),
                summary: format!(
                    "Task `{}` ({}) is overdue by {}m.",
                    t.title,
                    t.priority.as_str(),
                    overdue_mins.max(1)
                ),
                source_ref: SourceRef::Task(t.id),
                expires_at: None,
                inject_override: None,
            };
            let out = self.emit_or_update(draft, "heartbeat", active_pad).await?;
            if out.should_toast
                && let Some(b) = out.beacon
            {
                summary.changed_count += 1;
                summary.toast_candidates.push(b);
            }
        }

        Ok(summary)
    }

    /// Formats the compact token-budgeted `[ACTIVE ATTENTION BEACONS]` prompt block strictly isolated to `persona_id`.
    pub async fn format_context_block(
        &self,
        persona_id: PersonaId,
        token_budget: usize,
    ) -> Result<String, BeaconError> {
        if token_budget == 0 {
            return Ok(String::new());
        }
        let cfg = self.quiet_config();
        let all = self.repo.list_for_scope(Some(persona_id), false).await?;
        let char_cap = token_budget.saturating_mul(4);
        let mut lines = Vec::new();
        let mut used_chars = 30_usize;

        for b in all
            .into_iter()
            .filter(|b| {
                b.state == BeaconState::Active
                    && b.inject_into_context
                    && b.scope.visible_to(persona_id)
                    && b.salience.value() >= cfg.context_min_salience
            })
            .take(cfg.context_top_n.max(1))
        {
            let line = format!(
                "- [{} | {:.2}] {}: {}",
                b.severity.label(),
                b.salience.value(),
                b.title,
                b.summary
            );
            if used_chars + line.len() + 1 > char_cap {
                break;
            }
            used_chars += line.len() + 1;
            lines.push(line);
        }

        if lines.is_empty() {
            Ok(String::new())
        } else {
            Ok(format!("[ACTIVE ATTENTION BEACONS]\n{}", lines.join("\n")))
        }
    }
}
