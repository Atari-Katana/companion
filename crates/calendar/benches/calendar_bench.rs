//! Criterion benchmark for RFC 5545 RRULE expansion and schedule context assembly.

use chrono::{Duration, TimeZone, Utc};
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use dreadnought_calendar::{CalendarService, CreateEventParams, expand_rrule_occurrences};
use dreadnought_core::EventBus;
use dreadnought_storage::Database;

fn bench_calendar(c: &mut Criterion) {
    let start = Utc.with_ymd_and_hms(2026, 1, 1, 9, 0, 0).unwrap();
    let end = start + Duration::days(30);
    c.bench_function("calendar_rrule_expand_30_days", |b| {
        b.iter(|| {
            let occs = expand_rrule_occurrences(
                start,
                "America/New_York",
                "FREQ=DAILY;INTERVAL=1",
                start,
                end,
                64,
            )
            .expect("expand");
            black_box(occs.len())
        });
    });

    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let svc = rt.block_on(async {
        let db = Database::open_in_memory().await.expect("db");
        let svc = CalendarService::new(&db, EventBus::new(16));
        for i in 0..20 {
            let _ = svc
                .create_event(CreateEventParams {
                    title: format!("Meeting {i}"),
                    description: String::new(),
                    starts_at: start + Duration::hours(i),
                    ends_at: start + Duration::hours(i + 1),
                    timezone: "UTC".to_owned(),
                    rrule: None,
                    linked_task_id: None,
                })
                .await
                .expect("ev");
        }
        svc
    });

    c.bench_function("calendar_format_upcoming_schedule", |b| {
        b.to_async(&rt).iter(|| async {
            let out = svc
                .format_upcoming_schedule(start, 24)
                .await
                .expect("format");
            black_box(out.len())
        });
    });
}

criterion_group!(benches, bench_calendar);
criterion_main!(benches);
