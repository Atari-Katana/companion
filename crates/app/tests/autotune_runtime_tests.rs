use companion::AppRuntime;
use companion_core::AppConfig;
use companion_core::tuning::{current_tuning, reset_tuning};

#[test]
fn runtime_registers_5_heartbeat_autotuner_and_restores_saved_profile() {
    reset_tuning();
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut cfg = AppConfig::default();
    cfg.storage.database_path = tmp.path().join("autotune.db");
    cfg.typography.fonts_dir = tmp.path().join("fonts");
    cfg.library_dir = tmp.path().join("library");

    let (runtime, _bridge) = AppRuntime::start(cfg.clone()).expect("start runtime 1");
    let stats_rx = runtime.heartbeat().diagnostics();
    let diag = stats_rx.borrow().clone();
    assert!(
        diag.subscribers
            .iter()
            .any(|s| s.id == "companion_autotuner"),
        "expected companion_autotuner registered on HeartbeatService"
    );

    // Run a cycle and verify persisted profile reloads cleanly after restart.
    let tuner = runtime.autotuner();
    let rep = tuner.run_cycle(5);
    assert_eq!(rep.cycle, 1);
    let saved_json = current_tuning().to_json().expect("serialize profile");
    let repo_clone = runtime.repo().clone();
    runtime.block_on(async move {
        repo_clone
            .set_app_state("autotune_profile", &saved_json)
            .await
            .expect("save autotune profile");
    });
    let expected_threads = current_tuning().memory.bge_max_threads;
    runtime.shutdown();

    reset_tuning();
    let (runtime2, _bridge2) = AppRuntime::start(cfg).expect("start runtime 2");
    assert_eq!(current_tuning().memory.bge_max_threads, expected_threads);
    runtime2.shutdown();
    reset_tuning();
}
