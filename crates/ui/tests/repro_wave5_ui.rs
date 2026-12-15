//! Wave 5 boundary tests for schedule timestamp overflow handling (`ISS-032`).

use chrono::{DateTime, Utc};
use companion_ui::calendar::editors::parse_schedule_when;

#[test]
fn repro_iss032_parse_schedule_when_rejects_near_max_utc_overflow() {
    assert!(parse_schedule_when("", DateTime::<Utc>::MAX_UTC).is_err());
    assert!(parse_schedule_when("+1h", DateTime::<Utc>::MAX_UTC).is_err());
    assert!(parse_schedule_when("+30m", DateTime::<Utc>::MAX_UTC).is_err());
    assert!(parse_schedule_when("+1d", DateTime::<Utc>::MAX_UTC).is_err());
}
