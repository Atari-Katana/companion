//! Criterion microbenchmarks for Signal salience evaluation and context assembly.

use chrono::{Duration, Utc};
use companion_core::{EventId, PersonaId, SignalKind, SignalScope, SignalSeverity};
use companion_signals::{SalienceInput, compute_salience};
use criterion::{Criterion, black_box, criterion_group, criterion_main};

fn bench_signals(c: &mut Criterion) {
    let now = Utc::now();
    let pid = PersonaId::new();
    let kind = SignalKind::CalendarUpcoming {
        event_id: EventId::new(),
        starts_at: now + Duration::minutes(12),
    };

    c.bench_function("signals_compute_salience", |b| {
        let input = SalienceInput {
            scope: SignalScope::Persona(pid),
            kind: &kind,
            severity: SignalSeverity::Actionable,
            created_at: now - Duration::minutes(10),
            now,
            dismiss_ratio: 0.15,
            persona_pad: Some((0.4, 0.2)),
        };
        b.iter(|| compute_salience(black_box(&input)));
    });
}

criterion_group!(benches, bench_signals);
criterion_main!(benches);
