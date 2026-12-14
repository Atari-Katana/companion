//! Criterion microbenchmarks for Attention Beacon salience evaluation and context assembly.

use chrono::{Duration, Utc};
use criterion::{Criterion, black_box, criterion_group, criterion_main};
use dreadnought_beacons::{SalienceInput, compute_salience};
use dreadnought_core::{BeaconKind, BeaconScope, BeaconSeverity, EventId, PersonaId};

fn bench_beacons(c: &mut Criterion) {
    let now = Utc::now();
    let pid = PersonaId::new();
    let kind = BeaconKind::CalendarUpcoming {
        event_id: EventId::new(),
        starts_at: now + Duration::minutes(12),
    };

    c.bench_function("beacons_compute_salience", |b| {
        let input = SalienceInput {
            scope: BeaconScope::Persona(pid),
            kind: &kind,
            severity: BeaconSeverity::Actionable,
            created_at: now - Duration::minutes(10),
            now,
            dismiss_ratio: 0.15,
            persona_pad: Some((0.4, 0.2)),
        };
        b.iter(|| compute_salience(black_box(&input)));
    });
}

criterion_group!(benches, bench_beacons);
criterion_main!(benches);
