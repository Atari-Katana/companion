//! Interactive schedule form inputs, relative-offset parser, and timezone/priority controls.
//!
//! 1. Responsibility: Renders CRUD inputs/buttons and parses bounded relative or RFC 3339 timestamps.
//! 2. Why it exists: Replaces hardcoded calendar templates with real interactive schedule inputs (`ISS-028`).
//! 3. Architectural boundaries: Stateless GPUI action bar helper + pure timestamp parser.
//! 4. Dependencies: `chrono`, `gpui`, `companion-core`, `crate::{text_input,theme,typography}`.
//! 5. Relationships: Rendered inside `crates/ui/src/calendar/mod.rs`.

use chrono::{DateTime, TimeDelta, Utc};
use companion_core::{FontRole, RoutineTargetKind, TaskPriority};
use gpui::{Context, Div, KeyDownEvent, SharedString, Stateful, Window, div, prelude::*};

use super::CalendarInputField;
use crate::bridge::UiCommand;
use crate::text_input::UiTextInput;
use crate::theme::{ThemeColors, apply_font_role};
use crate::typography::FontManager;

/// Builds a [`UiCommand::CreateEvent`] from Schedule panel draft strings.
pub(crate) fn build_create_event_cmd(
    title_raw: &str,
    when_raw: &str,
    rrule_raw: &str,
    timezone: String,
    now: DateTime<Utc>,
) -> Result<UiCommand, String> {
    let start = parse_schedule_when(when_raw, now)?;
    let end = start
        .checked_add_signed(TimeDelta::hours(1))
        .ok_or_else(|| "timestamp overflow computing event end".to_owned())?;
    let title = if title_raw.trim().is_empty() {
        "Scheduled Event".to_owned()
    } else {
        title_raw.trim().to_owned()
    };
    let rrule = (!rrule_raw.trim().is_empty()).then(|| rrule_raw.trim().to_owned());
    Ok(UiCommand::CreateEvent {
        title,
        starts_at_rfc3339: start.to_rfc3339(),
        ends_at_rfc3339: end.to_rfc3339(),
        timezone,
        rrule,
    })
}

/// Builds a [`UiCommand::CreateTask`] from Schedule panel draft strings.
pub(crate) fn build_create_task_cmd(
    title_raw: &str,
    when_raw: &str,
    priority: TaskPriority,
    now: DateTime<Utc>,
) -> Result<UiCommand, String> {
    let due_at_rfc3339 = if when_raw.trim().is_empty() {
        let due = now
            .checked_add_signed(TimeDelta::days(1))
            .ok_or_else(|| "timestamp overflow computing default task due date".to_owned())?;
        Some(due.to_rfc3339())
    } else {
        Some(parse_schedule_when(when_raw, now)?.to_rfc3339())
    };
    let title = if title_raw.trim().is_empty() {
        "Follow-up Task".to_owned()
    } else {
        title_raw.trim().to_owned()
    };
    Ok(UiCommand::CreateTask {
        title,
        priority,
        due_at_rfc3339,
    })
}

/// Builds a [`UiCommand::CreateRoutine`] from Schedule panel draft strings.
pub(crate) fn build_create_routine_cmd(
    title_raw: &str,
    rrule_raw: &str,
    timezone: String,
    target_kind: RoutineTargetKind,
) -> UiCommand {
    let title = if title_raw.trim().is_empty() {
        "Daily Review".to_owned()
    } else {
        title_raw.trim().to_owned()
    };
    let rrule = if rrule_raw.trim().is_empty() {
        "FREQ=DAILY;INTERVAL=1".to_owned()
    } else {
        rrule_raw.trim().to_owned()
    };
    UiCommand::CreateRoutine {
        title,
        timezone,
        rrule,
        target_kind,
    }
}

const MAX_RELATIVE_DAYS: i64 = 3650;
const MAX_RELATIVE_HOURS: i64 = MAX_RELATIVE_DAYS * 24;
const MAX_RELATIVE_MINS: i64 = MAX_RELATIVE_HOURS * 60;

/// Parses a schedule start/due string as bounded relative offset (`+30m`, `+1h`, `+2d`) or RFC 3339.
/// Blank input defaults to `now + 1h`.
pub fn parse_schedule_when(raw: &str, now: DateTime<Utc>) -> Result<DateTime<Utc>, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return now
            .checked_add_signed(TimeDelta::hours(1))
            .ok_or_else(|| "timestamp overflow computing default schedule time".to_owned());
    }
    if let Some(rest) = trimmed.strip_prefix('+') {
        let Some((last_idx, unit_char)) = rest.char_indices().next_back() else {
            return Err(format!(
                "invalid relative offset '{trimmed}' (use e.g. +30m, +1h, +2d)"
            ));
        };
        let num_str = &rest[..last_idx];
        if num_str.is_empty() {
            return Err(format!(
                "invalid relative offset '{trimmed}' (use e.g. +30m, +1h, +2d)"
            ));
        }
        let qty: i64 = num_str
            .parse()
            .map_err(|_| format!("invalid relative number in '{trimmed}'"))?;
        if qty <= 0 {
            return Err(format!("relative offset '{trimmed}' must be positive"));
        }
        let delta = match unit_char {
            'm' | 'M' if qty <= MAX_RELATIVE_MINS => TimeDelta::try_minutes(qty),
            'h' | 'H' if qty <= MAX_RELATIVE_HOURS => TimeDelta::try_hours(qty),
            'd' | 'D' if qty <= MAX_RELATIVE_DAYS => TimeDelta::try_days(qty),
            _ => {
                return Err(format!(
                    "relative offset '{trimmed}' out of bounds (max {MAX_RELATIVE_DAYS}d, units m/h/d)"
                ));
            }
        }
        .ok_or_else(|| format!("relative offset '{trimmed}' overflow"))?;
        return now
            .checked_add_signed(delta)
            .ok_or_else(|| format!("timestamp overflow for '{trimmed}'"));
    }
    DateTime::parse_from_rfc3339(trimmed)
        .map(|dt| dt.with_timezone(&Utc))
        .map_err(|e| format!("invalid RFC 3339 or offset '{trimmed}': {e}"))
}

/// Renders interactive inputs and quick-create actions for Events, Tasks, and Routines.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_quick_editors<V: 'static>(
    draft_priority: TaskPriority,
    draft_timezone: &str,
    title_input: &UiTextInput,
    when_input: &UiTextInput,
    rrule_input: &UiTextInput,
    window: &Window,
    fonts: &FontManager,
    theme: &ThemeColors,
    on_cycle_priority: impl Fn(&mut V) + 'static,
    on_cycle_timezone: impl Fn(&mut V) + 'static,
    on_create_event: impl Fn(&mut V, String) + 'static,
    on_create_task: impl Fn(&mut V, TaskPriority) + 'static,
    on_create_routine: impl Fn(&mut V, String, RoutineTargetKind) + 'static,
    on_refresh: impl Fn(&mut V) + 'static,
    on_focus_input: impl Fn(&mut V, CalendarInputField, &mut Window) + Clone + 'static,
    on_key_input: impl Fn(&mut V, CalendarInputField, &KeyDownEvent, &mut Window, &mut Context<V>)
    + Clone
    + 'static,
    cx: &mut Context<V>,
) -> Div {
    let tz_ev = draft_timezone.to_owned();
    let tz_rt = draft_timezone.to_owned();
    let f1 = on_focus_input.clone();
    let k1 = on_key_input.clone();
    let f2 = on_focus_input.clone();
    let k2 = on_key_input.clone();
    let f3 = on_focus_input;
    let k3 = on_key_input;

    div()
        .flex()
        .flex_col()
        .gap_1p5()
        .child(title_input.render(
            window,
            fonts,
            theme,
            cx,
            move |this, w| f1(this, CalendarInputField::Title, w),
            move |this, ev, w, cx| k1(this, CalendarInputField::Title, ev, w, cx),
        ))
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap_1p5()
                .child(div().flex_1().min_w_0().child(when_input.render(
                    window,
                    fonts,
                    theme,
                    cx,
                    move |this, w| f2(this, CalendarInputField::When, w),
                    move |this, ev, w, cx| k2(this, CalendarInputField::When, ev, w, cx),
                )))
                .child(div().flex_1().min_w_0().child(rrule_input.render(
                    window,
                    fonts,
                    theme,
                    cx,
                    move |this, w| f3(this, CalendarInputField::Rrule, w),
                    move |this, ev, w, cx| k3(this, CalendarInputField::Rrule, ev, w, cx),
                ))),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1p5()
                .child(editor_btn(
                    "cal-cycle-tz-btn",
                    &format!("TZ: {draft_timezone}"),
                    theme.bg_card,
                    theme.text_primary,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_cycle_timezone(this);
                        cx.notify();
                    }),
                ))
                .child(editor_btn(
                    "cal-cycle-prio-btn",
                    &format!("Priority: {draft_priority:?}"),
                    theme.bg_card,
                    theme.text_primary,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_cycle_priority(this);
                        cx.notify();
                    }),
                ))
                .child(editor_btn(
                    "cal-new-ev-btn",
                    "+ Event",
                    theme.accent,
                    theme.text_on_accent,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_create_event(this, tz_ev.clone());
                        cx.notify();
                    }),
                ))
                .child(editor_btn(
                    "cal-new-task-btn",
                    "+ Task",
                    theme.accent,
                    theme.text_on_accent,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_create_task(this, draft_priority);
                        cx.notify();
                    }),
                ))
                .child(editor_btn(
                    "cal-new-routine-btn",
                    "+ Routine",
                    theme.bg_card,
                    theme.text_primary,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_create_routine(this, tz_rt.clone(), RoutineTargetKind::Both);
                        cx.notify();
                    }),
                ))
                .child(editor_btn(
                    "cal-refresh-btn",
                    "Sync / Catch-Up",
                    theme.bg_card,
                    theme.text_muted,
                    fonts,
                    cx.listener(move |this, _, _, cx| {
                        on_refresh(this);
                        cx.notify();
                    }),
                )),
        )
}

fn editor_btn(
    id: &'static str,
    label: &str,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    fonts: &FontManager,
    on_click: impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static,
) -> Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .px_2()
        .py_1()
        .rounded_sm()
        .border_1()
        .border_color(fg)
        .bg(bg)
        .text_color(fg)
        .cursor_pointer()
        .on_click(on_click)
        .child(apply_font_role(div(), fonts, FontRole::GeneralUi).child(label.to_owned()))
}

#[cfg(test)]
mod tests {
    use chrono::{DateTime, TimeDelta, Utc};
    use companion_core::TaskPriority;

    use super::{build_create_event_cmd, build_create_task_cmd, parse_schedule_when};

    #[test]
    fn wave5_schedule_builders_reject_max_utc_overflow_without_panic() {
        let max_rfc = DateTime::<Utc>::MAX_UTC.to_rfc3339();
        let near_max = DateTime::<Utc>::MAX_UTC - TimeDelta::minutes(30);
        assert!(
            build_create_event_cmd("Ev", "", "", "UTC".to_owned(), DateTime::<Utc>::MAX_UTC)
                .is_err()
        );
        assert!(build_create_event_cmd("Ev", "+1m", "", "UTC".to_owned(), near_max).is_err());
        assert!(build_create_event_cmd("Ev", &max_rfc, "", "UTC".to_owned(), Utc::now()).is_err());
        assert!(
            build_create_task_cmd("Task", "", TaskPriority::Medium, DateTime::<Utc>::MAX_UTC)
                .is_err()
        );
        assert!(parse_schedule_when("", DateTime::<Utc>::MAX_UTC).is_err());
    }
}
