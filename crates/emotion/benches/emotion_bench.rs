//! Criterion benchmarks for `PersonaEmotionSession` tick and snapshot performance.

use companion_core::PersonaId;
use companion_emotion::PersonaEmotionSession;
use criterion::{Criterion, criterion_group, criterion_main};

fn bench_emotion_tick_and_snapshot(c: &mut Criterion) {
    let pid = PersonaId::new();
    let mut session = PersonaEmotionSession::new(pid, [0.0, 0.0, 0.0], 0.05);

    c.bench_function("emotion_tick", |b| {
        b.iter(|| {
            let view = session.tick_with_hour(12);
            assert!(!view.basic_label.is_empty());
        });
    });

    c.bench_function("emotion_snapshot_serialize", |b| {
        b.iter(|| {
            let json = session.snapshot_json().expect("serialize");
            assert!(!json.is_empty());
        });
    });
}

criterion_group!(benches, bench_emotion_tick_and_snapshot);
criterion_main!(benches);
