//! Criterion benchmark for library metadata walking and document chunking.

use std::fs;

use criterion::{Criterion, black_box, criterion_group, criterion_main};
use dreadnought_core::{EventBus, PersonaId};
use dreadnought_library::{LibraryService, chunk_document_text};
use dreadnought_memory::EngramMemoryService;
use dreadnought_progress::ProgressService;
use dreadnought_storage::Database;
use tempfile::tempdir;

fn bench_library(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let tmp = tempdir().expect("tmp");
    for i in 0..50 {
        fs::write(
            tmp.path().join(format!("note_{i}.md")),
            "# Heading\n\nLocal benchmark note for library metadata scan.\n",
        )
        .expect("write note");
    }

    let svc = rt.block_on(async {
        let db = Database::open_in_memory().await.expect("db");
        let bus = EventBus::new(32);
        let mem = EngramMemoryService::open(&db, bus.clone())
            .await
            .expect("mem");
        let prog = ProgressService::new(500, bus.clone());
        let s = LibraryService::new(tmp.path().to_path_buf(), &db, mem, prog, bus);
        let _ = s.scan_once().await.expect("warmup scan 1");
        s
    });

    c.bench_function("library_metadata_scan_50_files", |b| {
        b.to_async(&rt).iter(|| async {
            let res = svc.scan_once().await.expect("scan");
            black_box(res.len())
        });
    });

    let sample_doc = "Rust systems architecture prioritizes ownership, zero-cost abstractions, and crash safety.\n\n".repeat(120);
    c.bench_function("library_chunk_10k_chars", |b| {
        b.iter(|| {
            let chunks = chunk_document_text(black_box(&sample_doc), 1200, 150);
            black_box(chunks.len())
        });
    });
    let _ = PersonaId::new();
}

criterion_group!(benches, bench_library);
criterion_main!(benches);
