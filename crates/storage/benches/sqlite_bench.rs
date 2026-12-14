//! Criterion benchmarks for SQLite WAL message persistence and reads.

use chrono::Utc;
use criterion::{Criterion, criterion_group, criterion_main};
use dreadnought_core::{MessageId, MessageRecord, MessageRole, MessageStatus};
use dreadnought_storage::{ChatRepository, Database};

fn bench_sqlite_ops(c: &mut Criterion) {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("tokio rt");
    let dir = tempfile::tempdir().expect("tempdir");
    let db_path = dir.path().join("bench.db");

    let (db, repo, pid, conv_id) = rt.block_on(async {
        let db = Database::open(&db_path, 5000).await.expect("open db");
        let repo = ChatRepository::new(db.clone());
        let pid = repo.ensure_default_persona().await.expect("persona");
        let conv = repo.create_conversation(pid, "Bench").await.expect("conv");
        (db, repo, pid, conv.id)
    });

    c.bench_function("sqlite_wal_insert_message", |b| {
        b.to_async(&rt).iter(|| async {
            let msg = MessageRecord {
                id: MessageId::new(),
                conversation_id: conv_id,
                persona_id: pid,
                role: MessageRole::User,
                content: "Benchmark payload message".to_owned(),
                reasoning_content: None,
                status: MessageStatus::Completed,
                token_count: Some(4),
                created_at: Utc::now(),
            };
            repo.insert_message(&msg).await.expect("insert");
        });
    });

    c.bench_function("sqlite_wal_list_messages", |b| {
        b.to_async(&rt).iter(|| async {
            let msgs = repo.list_messages(conv_id).await.expect("list");
            assert!(!msgs.is_empty());
        });
    });

    rt.block_on(db.close());
}

criterion_group!(benches, bench_sqlite_ops);
criterion_main!(benches);
