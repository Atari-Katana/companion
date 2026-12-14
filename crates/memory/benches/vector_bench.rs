//! Criterion benchmark for `ScopedSqliteVectorStore` cosine recall across 1,000 facts.

use criterion::{Criterion, criterion_group, criterion_main};
use dreadnought_core::{EventBus, PersonaId};
use dreadnought_memory::EngramMemoryService;
use dreadnought_storage::Database;
use engram::MemoryTier;

fn bench_vector_recall_1k(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("rt");
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("vec_bench.db");
    let pid = PersonaId::new();

    let (db, svc) = rt.block_on(async {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        let svc = EngramMemoryService::open(&db, EventBus::default())
            .await
            .expect("open svc");
        for i in 0..1000 {
            let text =
                format!("Knowledge fact number {i} about Rust systems and local GPU inference");
            svc.store_fact(pid, &text, MemoryTier::Knowledge, None, Some("bench"))
                .await
                .expect("store");
        }
        (db, svc)
    });

    c.bench_function("engram_scoped_vector_recall_1k", |b| {
        b.to_async(&rt).iter(|| async {
            let hits = svc
                .recall_for_turn(pid, "Rust GPU inference systems", 5)
                .await
                .expect("recall");
            assert_eq!(hits.len(), 5);
        });
    });

    rt.block_on(db.close());
}

criterion_group!(benches, bench_vector_recall_1k);
criterion_main!(benches);
