//! RFC 5545 recurrence evaluation, IANA timezone parsing, and DST transition handling.
//!
//! 1. Responsibility: Evaluates `RRULE` occurrences across timezones and resolves DST gaps/overlaps.
//! 2. Why it exists: Ensures spring-forward nonexistent times and fall-back ambiguous times never panic or drop events.
//! 3. Architectural boundaries: Pure scheduling utility over `rrule` and `chrono-tz`.
//! 4. Dependencies: `chrono`, `chrono-tz`, `rrule`, `crate::error::CalendarError`.
//! 5. Relationships: Called by `CalendarService` for routine catch-up and recurring event expansion.

use chrono::{DateTime, LocalResult, NaiveDateTime, TimeDelta, TimeZone, Timelike, Utc};
use chrono_tz::Tz as ChronoTz;
use rrule::{RRule, RRuleSet, Unvalidated};

use crate::error::CalendarError;

fn trunc_subsecs(dt: DateTime<Utc>) -> DateTime<Utc> {
    dt.with_nanosecond(0).unwrap_or(dt)
}

fn safe_rrule_utc(dt: DateTime<Utc>) -> DateTime<Utc> {
    let min = DateTime::<Utc>::MIN_UTC + TimeDelta::days(2);
    let max = DateTime::<Utc>::MAX_UTC - TimeDelta::days(2);
    dt.clamp(min, max)
}

/// Parses and validates an IANA timezone name (e.g., `"America/New_York"`, `"UTC"`).
pub fn parse_timezone(name: &str) -> Result<ChronoTz, CalendarError> {
    name.trim()
        .parse::<ChronoTz>()
        .map_err(|_| CalendarError::InvalidTimezone(name.to_owned()))
}

/// Resolves a naive local wall-clock timestamp in `tz` deterministically across DST transitions:
/// - `Single`: exact timestamp.
/// - `Ambiguous` (DST fall-back): selects the `.earliest()` occurrence.
/// - `None` (DST spring-forward gap): advances minute-by-minute (up to 180 min) to the first valid local instant.
#[must_use]
pub fn resolve_local_datetime(tz: ChronoTz, naive: NaiveDateTime) -> DateTime<ChronoTz> {
    match tz.from_local_datetime(&naive) {
        LocalResult::Single(dt) => dt,
        LocalResult::Ambiguous(earliest, _) => earliest,
        LocalResult::None => {
            for offset_min in 1_i64..=180 {
                let Some(candidate) = naive.checked_add_signed(TimeDelta::minutes(offset_min))
                else {
                    break;
                };
                match tz.from_local_datetime(&candidate) {
                    LocalResult::Single(dt) => return dt,
                    LocalResult::Ambiguous(earliest, _) => return earliest,
                    LocalResult::None => continue,
                }
            }
            tz.from_utc_datetime(&naive)
        }
    }
}

/// Validates an RFC 5545 `RRULE` syntax string paired with a valid timezone.
pub fn validate_rrule(
    rrule_str: &str,
    tz_name: &str,
    dtstart_utc: DateTime<Utc>,
) -> Result<(), CalendarError> {
    let tz = parse_timezone(tz_name)?;
    let rrule_tz: rrule::Tz = tz.into();
    let start_in_tz = trunc_subsecs(safe_rrule_utc(dtstart_utc)).with_timezone(&rrule_tz);
    let parsed: RRule<Unvalidated> =
        rrule_str
            .trim()
            .parse()
            .map_err(|e: rrule::RRuleError| CalendarError::InvalidRrule {
                rule: rrule_str.to_owned(),
                details: e.to_string(),
            })?;
    let _validated = parsed
        .validate(start_in_tz)
        .map_err(|e| CalendarError::InvalidRrule {
            rule: rrule_str.to_owned(),
            details: e.to_string(),
        })?;
    Ok(())
}

/// Expands RFC 5545 occurrences inside inclusive `[window_start, window_end]` up to `max_count`.
pub fn expand_rrule_occurrences(
    dtstart_utc: DateTime<Utc>,
    tz_name: &str,
    rrule_str: &str,
    window_start: DateTime<Utc>,
    window_end: DateTime<Utc>,
    max_count: u16,
) -> Result<Vec<DateTime<Utc>>, CalendarError> {
    if window_end < window_start {
        return Err(CalendarError::InvalidRange(
            "window_end must be >= window_start".to_owned(),
        ));
    }
    let tz = parse_timezone(tz_name)?;
    let rrule_tz: rrule::Tz = tz.into();
    let start_clamped = trunc_subsecs(safe_rrule_utc(dtstart_utc));
    let eff_start = trunc_subsecs(window_start).min(window_end);
    if eff_start > window_end {
        return Ok(Vec::new());
    }
    let eff_start_clamped = trunc_subsecs(safe_rrule_utc(eff_start));
    let window_end_clamped = safe_rrule_utc(window_end);
    if eff_start_clamped > window_end_clamped {
        return Ok(Vec::new());
    }
    let start_in_tz = start_clamped.with_timezone(&rrule_tz);

    let parsed: RRule<Unvalidated> =
        rrule_str
            .trim()
            .parse()
            .map_err(|e: rrule::RRuleError| CalendarError::InvalidRrule {
                rule: rrule_str.to_owned(),
                details: e.to_string(),
            })?;
    let validated = parsed
        .validate(start_in_tz)
        .map_err(|e| CalendarError::InvalidRrule {
            rule: rrule_str.to_owned(),
            details: e.to_string(),
        })?;

    if (eff_start_clamped - start_clamped).num_days() > 3_650_000 {
        return Ok(Vec::new());
    }

    let set = RRuleSet::new(start_in_tz)
        .rrule(validated)
        .after(eff_start_clamped.with_timezone(&rrule_tz))
        .before(window_end_clamped.with_timezone(&rrule_tz));

    let res = set.all(max_count.clamp(1, 2048));
    Ok(res
        .dates
        .into_iter()
        .map(|d| d.with_timezone(&Utc))
        .collect())
}
