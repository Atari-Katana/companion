//! Criterion microbenchmarks for Rig agent tool schema generation and argument sanitization.

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use dreadnought_agents::sanitize_args_json;
use dreadnought_agents::tools::tasks::TaskCreateArgs;
use rig_core::tool::args_schema;

fn bench_agent_overhead(c: &mut Criterion) {
    c.bench_function("agents_sanitize_args_json", |b| {
        let payload = r#"{"title":"Benchmark Task","api_key":"secret-token-xyz","priority":"high","nested":{"password":"hunter2","note":"ok"}}"#;
        b.iter(|| sanitize_args_json(black_box(payload)));
    });

    c.bench_function("agents_tool_schema_generate", |b| {
        b.iter(args_schema::<TaskCreateArgs>);
    });
}

criterion_group!(benches, bench_agent_overhead);
criterion_main!(benches);
