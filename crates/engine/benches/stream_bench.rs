//! Criterion benchmarks for reasoning/content stream parsing throughput.

use criterion::{Criterion, criterion_group, criterion_main};
use dreadnought_engine::ReasoningStreamParser;

fn bench_reasoning_parser(c: &mut Criterion) {
    let chunks = [
        "Analyzing request ",
        "<think>",
        "Let us verify all facts carefully ",
        "across multiple token deltas. ",
        "</think>",
        "Here is the clean markdown response ",
        "with zero reasoning leakage.",
    ];
    c.bench_function("reasoning_stream_parser_turn", |b| {
        b.iter(|| {
            let mut parser = ReasoningStreamParser::new();
            let mut count = 0usize;
            for chunk in chunks {
                count += parser.push_content(chunk).len();
            }
            count += parser.finish().len();
            assert!(count > 0);
        });
    });
}

criterion_group!(benches, bench_reasoning_parser);
criterion_main!(benches);
