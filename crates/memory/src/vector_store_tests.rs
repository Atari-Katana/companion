use super::*;

#[tokio::test]
async fn search_top_k_tie_breaking_and_cosine_with_stored_match() {
    let db = companion_storage::Database::open_in_memory()
        .await
        .expect("open db");
    let store = ScopedSqliteVectorStore::open(db.pool().clone(), 4)
        .await
        .expect("open store");
    let scope = Scope::user("org", "u1");
    let meta = serde_json::json!({ "scope_key": "org:u1" });
    let (a, b, c, d) = (
        FactId::new_v4(),
        FactId::new_v4(),
        FactId::new_v4(),
        FactId::new_v4(),
    );

    store
        .upsert(a, vec![1.0, 0.0, 0.0, 0.0], meta.clone())
        .await
        .unwrap();
    store
        .upsert(b, vec![0.6, 0.8, 0.0, 0.0], meta.clone())
        .await
        .unwrap();
    store
        .upsert(c, vec![0.6, 0.8, 0.0, 0.0], meta.clone())
        .await
        .unwrap();
    store
        .upsert(d, vec![0.0, 1.0, 0.0, 0.0], meta)
        .await
        .unwrap();

    let q = [1.0_f32, 0.0, 0.0, 0.0];
    let filter = VectorFilter {
        scope: Some(scope.clone()),
        min_score: None,
    };
    let hits = store.search(&q, &filter, 3).await.unwrap();
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].id, a);
    let (tied_min, tied_max) = if b < c { (b, c) } else { (c, b) };
    assert_eq!(hits[1].id, tied_min);
    assert_eq!(hits[2].id, tied_max);

    let empty_hits = store.search(&q, &filter, 0).await.unwrap();
    assert!(empty_hits.is_empty());

    assert!((store.cosine_with_stored(&scope, b, &q, 1.0).unwrap() - 0.6).abs() < 1e-5);
    assert!(
        store
            .cosine_with_stored(&scope, FactId::new_v4(), &q, 1.0)
            .is_none()
    );
}
