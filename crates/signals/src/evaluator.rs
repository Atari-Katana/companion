//! Startup reconciliation, 5-second heartbeat evaluation, and context prompt formatting for Signals.
//!
//! 1. Responsibility: Implements `reconcile_startup`, `evaluate_tick`, and `format_context_block` on `SignalService`.
//! 2. Why it exists: Keeps `crates/signals/src/engine.rs` concise and well under the 500-line ceiling.
//! 3. Architectural boundaries: Service implementation module sharing `SignalService` internals cleanly.
//! 4. Dependencies: `chrono`, `companion-{core,storage}`, `crate::{engine,error,lifecycle}`.
//! 5. Relationships: Invoked at boot (`runtime.rs`), every 5s (`SignalEvaluatorSubscriber`), and per turn (`turn_runner.rs`).

use std::collections::HashMap;

use chrono::{DateTime, Duration, Local, TimeDelta, Timelike, Utc};
use chrono_tz::Tz as ChronoTz;
use companion_core::{
    CalendarEvent, EventStatus, PersonaId, Signal, SignalKind, SignalScope, SignalSeverity,
    SignalState, SourceRef, TaskPriority, TaskStatus,
};
use rrule::{RRule, RRuleSet, Unvalidated};

use crate::engine::{SignalDraft, SignalService, TickEvaluationSummary};
use crate::error::SignalError;
use crate::lifecycle::{TransitionAction, validate_and_apply_transition};
use crate::salience::score_signal_salience;

impl SignalService {
    pub(crate) async fn cached_dismiss_ratio(
        &self,
        cache: &mut HashMap<&'static str, f32>,
        kind_key: &'static str,
    ) -> f32 {
        if let Some(&ratio) = cache.get(kind_key) {
            return ratio;
        }
        let ratio = self.repo.dismiss_ratio(kind_key).await.unwrap_or(0.0);
        cache.insert(kind_key, ratio);
        ratio
    }

    async fn resolve_stale_target(
        &self,
        b: &mut Signal,
        now: DateTime<Utc>,
        actor: &str,
    ) -> Result<bool, SignalError> {
        match b.kind {
            SignalKind::TaskOverdue { task_id, .. } => {
                let stale = match self.cal_repo.get_task(task_id).await? {
                    None => true,
                    Some(t) => {
                        matches!(t.status, TaskStatus::Done | TaskStatus::Cancelled)
                            || t.due_at.is_none_or(|d| d > now)
                    }
                };
                if stale {
                    let (from, _) = validate_and_apply_transition(
                        b,
                        TransitionAction::Resolve {
                            note: Some("task completed, rescheduled, or removed".to_owned()),
                        },
                        now,
                    )?;
                    self.repo
                        .transition_signal_tx(b, from, actor, "underlying task no longer overdue")
                        .await?;
                    return Ok(true);
                }
            }
            SignalKind::CalendarUpcoming { event_id, .. } => {
                let stale = match self.cal_repo.get_event(event_id).await? {
                    None => true,
                    Some(ev) => {
                        matches!(ev.status, EventStatus::Completed | EventStatus::Cancelled)
                            || (ev.rrule.is_none() && ev.ends_at <= now)
                    }
                };
                if stale {
                    let (from, _) = validate_and_apply_transition(
                        b,
                        TransitionAction::Resolve {
                            note: Some("event completed, ended, or removed".to_owned()),
                        },
                        now,
                    )?;
                    self.repo
                        .transition_signal_tx(b, from, actor, "underlying event no longer active")
                        .await?;
                    return Ok(true);
                }
            }
            _ => {}
        }
        Ok(false)
    }

    /// Reconciles overdue snoozes, expired TTLs, and signals whose underlying SQLite tasks/events completed.
    pub async fn reconcile_startup(&self, now: DateTime<Utc>) -> Result<usize, SignalError> {
        let open = self.repo.list_open_all().await?;
        let mut touched = 0_usize;

        for mut b in open {
            if self
                .resolve_stale_target(&mut b, now, "startup_reconcile")
                .await?
            {
                touched += 1;
                continue;
            }

            if b.expires_at.is_some_and(|exp| now >= exp)
                && matches!(
                    b.state,
                    SignalState::Active
                        | SignalState::Acknowledged { .. }
                        | SignalState::Snoozed { .. }
                )
            {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::Expire, now)?;
                self.repo
                    .transition_signal_tx(&b, from, "startup_reconcile", "TTL expired")
                    .await?;
                touched += 1;
            } else if matches!(b.state, SignalState::Snoozed { until } if now >= until) {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::WakeFromSnooze, now)?;
                self.repo
                    .transition_signal_tx(&b, from, "startup_reconcile", "snooze elapsed")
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
    ) -> Result<TickEvaluationSummary, SignalError> {
        let mut summary = TickEvaluationSummary::default();
        let now_local = Local::now().time();
        let mut dismiss_ratios: HashMap<&'static str, f32> = HashMap::new();
        let open = self.repo.list_open_all().await?;

        for mut b in open {
            if self.resolve_stale_target(&mut b, now, "heartbeat").await? {
                summary.changed_count += 1;
                continue;
            }

            let expired_ttl = b.expires_at.is_some_and(|exp| now >= exp);
            let stale_low = matches!(
                b.severity,
                SignalSeverity::Ambient | SignalSeverity::Advisory
            ) && b.expires_at.is_none()
                && now.signed_duration_since(b.updated_at).num_minutes() >= 120;
            if (expired_ttl || stale_low)
                && matches!(
                    b.state,
                    SignalState::Active
                        | SignalState::Acknowledged { .. }
                        | SignalState::Snoozed { .. }
                )
            {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::Expire, now)?;
                self.repo
                    .transition_signal_tx(&b, from, "heartbeat", "auto-expired stale signal")
                    .await?;
                summary.changed_count += 1;
                continue;
            }

            if matches!(b.state, SignalState::Snoozed { until } if now >= until) {
                let (from, _) =
                    validate_and_apply_transition(&mut b, TransitionAction::WakeFromSnooze, now)?;
                self.repo
                    .transition_signal_tx(&b, from, "heartbeat", "snooze timer elapsed")
                    .await?;
                summary.changed_count += 1;
                let rule = self.repo.load_or_default_rule(b.kind.kind_key()).await?;
                if !self.is_suppressed_at(b.severity, &rule, now_local) {
                    summary.toast_candidates.push(b);
                }
                continue;
            }

            if b.state == SignalState::Active
                && !matches!(
                    b.kind,
                    SignalKind::TaskOverdue { .. } | SignalKind::CalendarUpcoming { .. }
                )
            {
                let dismiss_ratio = self
                    .cached_dismiss_ratio(&mut dismiss_ratios, b.kind.kind_key())
                    .await;
                let new_salience = score_signal_salience(
                    b.scope,
                    &b.kind,
                    b.severity,
                    b.created_at,
                    now,
                    dismiss_ratio,
                    active_pad,
                );
                if (new_salience.value() - b.salience.value()).abs() >= 0.01 {
                    b.salience = new_salience;
                    b.updated_at = now;
                    self.repo.update_open_signal(&b).await?;
                    summary.changed_count += 1;
                }
            }
        }

        // Calendar escalation: 30m -> Advisory, 10m -> Actionable, <=2m -> Urgent
        let events = self.cal_repo.list_scheduled_events().await?;
        for ev in events {
            let occurrences = match expand_upcoming_event_windows(&ev, now) {
                Ok(list) => list,
                Err(err) => {
                    tracing::warn!(event_id = %ev.id, %err, "Failed to expand recurring event RRULE");
                    continue;
                }
            };
            for occ in occurrences {
                let mins_until = occ.starts_at.signed_duration_since(now).num_minutes();
                if !(-5..=30).contains(&mins_until) {
                    continue;
                }
                let severity = if mins_until <= 2 {
                    SignalSeverity::Urgent
                } else if mins_until <= 10 {
                    SignalSeverity::Actionable
                } else {
                    SignalSeverity::Advisory
                };
                let draft = SignalDraft {
                    scope: SignalScope::Global,
                    kind: SignalKind::CalendarUpcoming {
                        event_id: ev.id,
                        starts_at: occ.starts_at,
                    },
                    severity,
                    dedup_key: occ.dedup_key,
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
                    expires_at: Some(occ.ends_at),
                    inject_override: None,
                };
                let (out, changed) = self
                    .emit_or_update_tracked(
                        draft,
                        "heartbeat",
                        active_pad,
                        now,
                        Some(&mut dismiss_ratios),
                    )
                    .await?;
                if changed {
                    summary.changed_count += 1;
                }
                if out.should_toast
                    && let Some(b) = out.signal
                {
                    summary.toast_candidates.push(b);
                }
            }
        }

        // Task overdue evaluation
        let tasks = self.cal_repo.list_open_tasks_shallow().await?;
        for t in tasks {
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
                SignalSeverity::Urgent
            } else {
                SignalSeverity::Actionable
            };
            let draft = SignalDraft {
                scope: SignalScope::Global,
                kind: SignalKind::TaskOverdue {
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
            let (out, changed) = self
                .emit_or_update_tracked(
                    draft,
                    "heartbeat",
                    active_pad,
                    now,
                    Some(&mut dismiss_ratios),
                )
                .await?;
            if changed {
                summary.changed_count += 1;
            }
            if out.should_toast
                && let Some(b) = out.signal
            {
                summary.toast_candidates.push(b);
            }
        }

        Ok(summary)
    }

    /// Formats the compact token-budgeted `[ACTIVE SIGNALS]` prompt block strictly isolated to `persona_id`.
    pub async fn format_context_block(
        &self,
        persona_id: PersonaId,
        token_budget: usize,
    ) -> Result<String, SignalError> {
        if token_budget == 0 {
            return Ok(String::new());
        }
        let cfg = self.quiet_config();
        let all = self
            .repo
            .list_context_active_for_scope(
                persona_id,
                cfg.context_min_salience,
                cfg.context_top_n.max(1),
            )
            .await?;
        let char_cap = token_budget.saturating_mul(4);
        let mut lines = Vec::new();
        let mut used_chars = 30_usize;

        for b in all {
            if !b.scope.visible_to(persona_id) {
                continue;
            }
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
            Ok(format!("[ACTIVE SIGNALS]\n{}", lines.join("\n")))
        }
    }
}

struct UpcomingWindow {
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    dedup_key: String,
}

fn safe_rrule_utc(dt: DateTime<Utc>) -> DateTime<Utc> {
    let min = DateTime::<Utc>::MIN_UTC + TimeDelta::days(2);
    let max = DateTime::<Utc>::MAX_UTC - TimeDelta::days(2);
    dt.clamp(min, max)
}

fn expand_upcoming_event_windows(
    ev: &CalendarEvent,
    now: DateTime<Utc>,
) -> Result<Vec<UpcomingWindow>, String> {
    let dur = ev
        .ends_at
        .signed_duration_since(ev.starts_at)
        .max(Duration::zero());
    let Some(ref rule_str) = ev.rrule else {
        return Ok(if ev.ends_at > now {
            vec![UpcomingWindow {
                starts_at: ev.starts_at,
                ends_at: ev.ends_at,
                dedup_key: format!("calendar:event:{}", ev.id),
            }]
        } else {
            Vec::new()
        });
    };

    let tz: ChronoTz = ev
        .timezone
        .trim()
        .parse()
        .map_err(|_| format!("invalid timezone `{}`", ev.timezone))?;
    let rrule_tz: rrule::Tz = tz.into();
    let trunc = |dt: DateTime<Utc>| dt.with_nanosecond(0).unwrap_or(dt);
    let win_start = trunc(
        now.checked_sub_signed(dur)
            .unwrap_or(DateTime::<Utc>::MIN_UTC)
            .checked_sub_signed(TimeDelta::minutes(5))
            .unwrap_or(DateTime::<Utc>::MIN_UTC)
            .max(ev.starts_at),
    );
    let win_end = now
        .checked_add_signed(TimeDelta::minutes(35))
        .unwrap_or(DateTime::<Utc>::MAX_UTC);
    if win_start > win_end {
        return Ok(Vec::new());
    }
    let start_clamped = trunc(safe_rrule_utc(ev.starts_at));
    let win_start_clamped = trunc(safe_rrule_utc(win_start));
    let win_end_clamped = safe_rrule_utc(win_end);
    if win_start_clamped > win_end_clamped
        || (win_start_clamped - start_clamped).num_days() > 3_650_000
    {
        return Ok(Vec::new());
    }
    let start_in_tz = start_clamped.with_timezone(&rrule_tz);
    let parsed: RRule<Unvalidated> = rule_str
        .trim()
        .parse()
        .map_err(|e: rrule::RRuleError| e.to_string())?;
    let validated = parsed.validate(start_in_tz).map_err(|e| e.to_string())?;
    let set = RRuleSet::new(start_in_tz)
        .rrule(validated)
        .after(win_start_clamped.with_timezone(&rrule_tz))
        .before(win_end_clamped.with_timezone(&rrule_tz));

    Ok(set
        .all(32)
        .dates
        .into_iter()
        .filter_map(|occ| {
            let starts_at = occ.with_timezone(&Utc);
            let ends_at = starts_at
                .checked_add_signed(dur)
                .unwrap_or(DateTime::<Utc>::MAX_UTC);
            (ends_at > now).then(|| UpcomingWindow {
                starts_at,
                ends_at,
                dedup_key: format!("calendar:event:{}:{}", ev.id, starts_at.timestamp()),
            })
        })
        .collect())
}
