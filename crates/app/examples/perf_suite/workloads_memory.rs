//! Populated-memory workload benchmark (`0`, `1k`, `10k`, `50k`, `100k` real BGE memories).

use std::path::{Path, PathBuf};
use std::time::Instant;

use companion::AppRuntime;
use companion_core::{AppConfig, EventBus, PersonaId};
use companion_memory::{
    BgeSmallEmbedder, EngramMemoryService, ScopedSqliteVectorStore, persona_scope, scope_key,
};
use companion_persona::PersonaManager;
use companion_storage::Database;
use engram::{Fact, FactStore, MemoryTier, SqliteFactStore, VectorStore};
use serde::Serialize;

use crate::metrics::{
    DistStats, UiEventRouter, calc_stats, cpu_pct, sample_proc, sqlite_bytes, wait_slots_idle,
};
use crate::workloads_baseline::execute_companion_turn;

const DOMAINS: [&str; 8] = [
    "architecture notes on SQLite WAL checkpointing",
    "Rust lifetime elision patterns in async futures",
    "CUDA kernel occupancy tuning on Ada/Blackwell GPUs",
    "Linux perf hardware cache miss counters",
    "Engram vector recall scoping and cosine normalization",
    "Tokio work-stealing scheduler queue dynamics",
    "Dreadnought FP8 KV-cache prefix hashing boundaries",
    "Emotional PAD inertia trajectories in dialogue",
];

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MemoryTierReport {
    pub target_memories: usize,
    pub actual_memories: usize,
    pub cold_open_ms: f64,
    pub embed_single_ms: DistStats,
    pub cold_recall_ms: DistStats,
    pub warm_recall_ms: DistStats,
    pub scope_recall_hits_mean: f64,
    pub needle_hit_rate: f64,
    pub list_count_ms: f64,
    pub persist_fact_ms: DistStats,
    pub live_ttft_ms: DistStats,
    pub live_decode_tok_s: DistStats,
    pub rss_kib: u64,
    pub db_bytes: u64,
    pub cpu_pct: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub(crate) struct MemoryWorkloadReport {
    pub fixture_build_s: f64,
    pub bge_device: String,
    pub tiers: Vec<MemoryTierReport>,
}

fn fixture_path(dir: &Path, tier: usize) -> PathBuf {
    dir.join(format!("tier_{tier}.db"))
}

fn synthetic_fact_text(idx: usize) -> String {
    if idx == 123 {
        return "NEEDLE_ALPHA: Companion benchmark project codename is ObsidianFalcon-42 deployed on port 1337.".to_owned();
    }
    if idx == 777 {
        return "NEEDLE_BETA: Favorite nightly profiling command is perf record call-graph dwarf on Ryzen 5900X.".to_owned();
    }
    let dom = DOMAINS[idx % DOMAINS.len()];
    format!(
        "Fact #{idx} covering {dom} with batch shard {} and verification epoch {}.",
        (idx / 7) % 97,
        idx % 19
    )
}

/// Ensures real production SQLite fixtures (`facts` + `engram_vectors` + default persona) exist per tier.
pub(crate) fn ensure_memory_fixtures(fixtures_dir: &Path, tiers: &[usize]) -> Result<f64, String> {
    std::fs::create_dir_all(fixtures_dir).map_err(|e| e.to_string())?;
    let max_tier = *tiers.iter().max().unwrap_or(&0);
    if tiers
        .iter()
        .all(|&t| fixture_path(fixtures_dir, t).exists())
    {
        return Ok(0.0);
    }

    let t_start = Instant::now();
    let bge = BgeSmallEmbedder::discover_cached()
        .ok_or_else(|| "BGE discover_cached failed: model not found in cache".to_owned())?;
    let work_db_path = fixtures_dir.join("seed_work.db");
    let _ = std::fs::remove_file(&work_db_path);
    let _ = std::fs::remove_file(format!("{}-wal", work_db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", work_db_path.display()));

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(4)
        .enable_all()
        .build()
        .map_err(|e| e.to_string())?;

    let (db, fact_store, vec_store, persona_id) = rt.block_on(async {
        let db = Database::open(&work_db_path, 5000)
            .await
            .map_err(|e| e.to_string())?;
        let bus = EventBus::new(64);
        let mem = EngramMemoryService::open_production(&db, bus.clone(), None)
            .await
            .map_err(|e| e.to_string())?;
        let pm = PersonaManager::initialize(&db, mem, bus)
            .await
            .map_err(|e| e.to_string())?;
        let pid = pm.active_persona_id();
        let fs = SqliteFactStore::new(db.pool().clone());
        let vs = ScopedSqliteVectorStore::open(db.pool().clone(), 384)
            .await
            .map_err(|e| e.to_string())?;
        Ok::<_, String>((db, fs, vs, pid))
    })?;

    if tiers.contains(&0) && !fixture_path(fixtures_dir, 0).exists() {
        copy_sqlite_bundle(&work_db_path, &fixture_path(fixtures_dir, 0))?;
    }

    let scope = persona_scope(persona_id);
    let sk = scope_key(persona_id);
    let threads = std::thread::available_parallelism()
        .map_or(8, |n| n.get())
        .clamp(4, 16);
    // Keep internal BGE pool single-threaded during outer data-parallel seeding.
    let mut cfg = (*companion_core::tuning::current_tuning()).clone();
    let prev_bge_threads = cfg.memory.bge_max_threads;
    cfg.memory.bge_max_threads = 1;
    companion_core::tuning::install_tuning(cfg.clone());

    let mut seeded = 0_usize;
    let mut sorted_tiers: Vec<usize> = tiers.iter().copied().filter(|&t| t > 0).collect();
    sorted_tiers.sort_unstable();

    for tier in sorted_tiers {
        let target_path = fixture_path(fixtures_dir, tier);
        while seeded < tier {
            let chunk_end = (seeded + 1000).min(tier);
            let texts: Vec<String> = (seeded..chunk_end).map(synthetic_fact_text).collect();
            let embeddings = embed_parallel_chunk(&bge, &texts, threads)?;

            rt.block_on(async {
                for (text, emb) in texts.into_iter().zip(embeddings) {
                    let mut fact = Fact::new(&text, scope.clone());
                    fact.tier = MemoryTier::Knowledge;
                    fact.category = Some("benchmark".to_owned());
                    let id = fact_store
                        .insert_fact(fact)
                        .await
                        .map_err(|e| e.to_string())?;
                    let meta = serde_json::json!({ "fact_id": id.to_string(), "scope_key": sk });
                    vec_store
                        .upsert(id, emb, meta)
                        .await
                        .map_err(|e| e.to_string())?;
                }
                Ok::<_, String>(())
            })?;

            seeded = chunk_end;
            if seeded.is_multiple_of(5000) || seeded == max_tier {
                println!(
                    "  [Memory Seed] {seeded}/{max_tier} real BGE vectors ({:.1}s)",
                    t_start.elapsed().as_secs_f64()
                );
            }
        }
        if !target_path.exists() {
            copy_sqlite_bundle(&work_db_path, &target_path)?;
        }
    }

    cfg.memory.bge_max_threads = prev_bge_threads;
    companion_core::tuning::install_tuning(cfg);
    drop(vec_store);
    drop(fact_store);
    rt.block_on(db.close());
    let _ = std::fs::remove_file(&work_db_path);
    let _ = std::fs::remove_file(format!("{}-wal", work_db_path.display()));
    let _ = std::fs::remove_file(format!("{}-shm", work_db_path.display()));
    Ok(t_start.elapsed().as_secs_f64())
}

fn copy_sqlite_bundle(src: &Path, dst: &Path) -> Result<(), String> {
    std::fs::copy(src, dst).map_err(|e| e.to_string())?;
    for suffix in ["-wal", "-shm"] {
        let src_s = PathBuf::from(format!("{}{suffix}", src.display()));
        let dst_s = PathBuf::from(format!("{}{suffix}", dst.display()));
        let _ = std::fs::remove_file(&dst_s);
        if src_s.exists() {
            std::fs::copy(&src_s, &dst_s).map_err(|e| e.to_string())?;
        }
    }
    Ok(())
}

fn embed_parallel_chunk(
    bge: &BgeSmallEmbedder,
    texts: &[String],
    threads: usize,
) -> Result<Vec<Vec<f32>>, String> {
    let chunk_size = texts.len().div_ceil(threads).max(1);
    let mut parts: Vec<Result<Vec<Vec<f32>>, String>> = Vec::with_capacity(threads);
    std::thread::scope(|s| {
        let handles: Vec<_> = texts
            .chunks(chunk_size)
            .map(|chunk| {
                s.spawn(move || {
                    let refs: Vec<&str> = chunk.iter().map(String::as_str).collect();
                    bge.embed_batch(&refs).map_err(|e| e.to_string())
                })
            })
            .collect();
        for h in handles {
            let joined = match h.join() {
                Ok(res) => res,
                Err(_) => Err("embed seed worker panicked".to_owned()),
            };
            parts.push(joined);
        }
    });
    let mut all = Vec::with_capacity(texts.len());
    for res in parts {
        all.extend(res?);
    }
    Ok(all)
}

pub(crate) fn run_memory_tiers(
    url: &str,
    model_id: &str,
    fixtures_dir: &Path,
    tiers: &[usize],
) -> Result<MemoryWorkloadReport, String> {
    let build_s = ensure_memory_fixtures(fixtures_dir, tiers)?;
    let bge = BgeSmallEmbedder::discover_cached()
        .ok_or_else(|| "BGE discover_cached failed: model not found in cache".to_owned())?;
    let mut reports = Vec::with_capacity(tiers.len());

    for &tier in tiers {
        let tmp = tempfile::tempdir().map_err(|e| e.to_string())?;
        let db_path = tmp.path().join("mem-tier.db");
        copy_sqlite_bundle(&fixture_path(fixtures_dir, tier), &db_path)?;

        let mut app_cfg = AppConfig::default();
        app_cfg.engine.base_url = url.to_owned();
        app_cfg.engine.model_id = Some(model_id.to_owned());
        app_cfg.storage.database_path = db_path.clone();
        app_cfg.typography.fonts_dir = tmp.path().join("fonts");
        app_cfg.library_dir = tmp.path().join("lib");

        let boot_t0 = Instant::now();
        let (app, mut bridge) = AppRuntime::start(app_cfg)?;
        let cold_open_ms = boot_t0.elapsed().as_secs_f64() * 1000.0;

        let event_rx = bridge.event_rx.take().ok_or("missing event_rx")?;
        let router = app.block_on(async { UiEventRouter::spawn(event_rx) });
        let cid = app.block_on(router.wait_ready())?;
        let mut conv_rx = router.subscribe_conversation(cid);
        let pid: PersonaId = app.persona_manager().active_persona_id();

        let before = sample_proc();
        let phase_t0 = Instant::now();

        let t_list = Instant::now();
        let fact_count = app
            .block_on(app.memory().list_persona_facts(pid))
            .map_err(|e| e.to_string())?
            .len();
        let list_count_ms = t_list.elapsed().as_secs_f64() * 1000.0;

        // Embed standalone timing
        let mut embed_ms = Vec::with_capacity(10);
        for i in 0..10 {
            let q = format!("Standalone embed query {i} {}", DOMAINS[i % DOMAINS.len()]);
            let es = Instant::now();
            let _ = bge.embed_batch(&[q.as_str()]).map_err(|e| e.to_string())?;
            embed_ms.push(es.elapsed().as_secs_f64() * 1000.0);
        }

        // Cold vs warm recall latency
        let mut cold_ms = Vec::with_capacity(10);
        let mut warm_ms = Vec::with_capacity(10);
        let mut hit_counts = Vec::with_capacity(10);
        for i in 0..10 {
            let q = format!(
                "Cold memory recall probe #{i} tier {tier}: {}",
                DOMAINS[i % DOMAINS.len()]
            );
            let cs = Instant::now();
            let res = app
                .block_on(app.memory().recall_for_turn(pid, &q, 8))
                .map_err(|e| e.to_string())?;
            cold_ms.push(cs.elapsed().as_secs_f64() * 1000.0);
            hit_counts.push(res.len() as f64);

            let ws = Instant::now();
            let _ = app
                .block_on(app.memory().recall_for_turn(pid, &q, 8))
                .map_err(|e| e.to_string())?;
            warm_ms.push(ws.elapsed().as_secs_f64() * 1000.0);
        }

        // Correctness check on needle facts for populated DBs
        let needle_hit_rate = if tier >= 1000 {
            let n1 = app
                .block_on(app.memory().recall_for_turn(
                    pid,
                    "What is the Companion benchmark project codename ObsidianFalcon-42?",
                    8,
                ))
                .map_err(|e| e.to_string())?;
            let n2 = app
                .block_on(app.memory().recall_for_turn(
                    pid,
                    "What is the favorite nightly profiling command perf record dwarf?",
                    8,
                ))
                .map_err(|e| e.to_string())?;
            let h1 = usize::from(n1.iter().any(|f| f.text.contains("NEEDLE_ALPHA")));
            let h2 = usize::from(n2.iter().any(|f| f.text.contains("NEEDLE_BETA")));
            (h1 + h2) as f64 / 2.0
        } else {
            1.0
        };

        // Persistence benchmark (5 real facts written through production store)
        let mut persist_ms = Vec::with_capacity(5);
        for p in 0..5 {
            let ps = Instant::now();
            let _ = app
                .block_on(app.memory().store_fact(
                    pid,
                    &format!("Live persistence probe {p} at tier {tier}"),
                    MemoryTier::Conversation,
                    Some("benchmark"),
                    Some("perf_suite"),
                ))
                .map_err(|e| e.to_string())?;
            persist_ms.push(ps.elapsed().as_secs_f64() * 1000.0);
        }

        // Live E2E turns under populated memory
        let mut live_ttft = Vec::with_capacity(5);
        let mut live_dec = Vec::with_capacity(5);
        for t in 0..5 {
            let prompt = format!(
                "Memory tier {tier} turn {t}: Explain {} in 15 words.",
                DOMAINS[t % DOMAINS.len()]
            );
            let sample = app.block_on(execute_companion_turn(
                &bridge.cmd_tx,
                &mut conv_rx,
                cid,
                &prompt,
            ))?;
            live_ttft.push(sample.ttft_ms);
            live_dec.push(sample.decode_tok_s);
            app.block_on(wait_slots_idle(url));
        }

        let after = sample_proc();
        let wall = phase_t0.elapsed();
        let db_b = sqlite_bytes(&db_path);
        let hits_mean = if hit_counts.is_empty() {
            0.0
        } else {
            hit_counts.iter().sum::<f64>() / hit_counts.len() as f64
        };
        router.abort();
        app.shutdown();

        reports.push(MemoryTierReport {
            target_memories: tier,
            actual_memories: fact_count,
            cold_open_ms,
            embed_single_ms: calc_stats(&embed_ms),
            cold_recall_ms: calc_stats(&cold_ms),
            warm_recall_ms: calc_stats(&warm_ms),
            scope_recall_hits_mean: hits_mean,
            needle_hit_rate,
            list_count_ms,
            persist_fact_ms: calc_stats(&persist_ms),
            live_ttft_ms: calc_stats(&live_ttft),
            live_decode_tok_s: calc_stats(&live_dec),
            rss_kib: after.rss_kib,
            db_bytes: db_b,
            cpu_pct: cpu_pct(before, after, wall),
        });
    }

    Ok(MemoryWorkloadReport {
        fixture_build_s: build_s,
        bge_device: "cpu_pure_rust".to_owned(),
        tiers: reports,
    })
}
