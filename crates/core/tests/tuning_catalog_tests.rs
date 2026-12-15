use std::collections::HashSet;
use std::sync::Mutex;

use companion_core::tuning::{
    CURRENT_PROFILE_VERSION, TunableBounds, TunableValue, TuningConfig, TuningDomain,
    all_descriptors, current_tuning, descriptor_by_key, global_telemetry, install_tuning,
    reset_tuning,
};

static LIVE_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn catalog_has_at_least_100_unique_descriptors_covering_all_domains() {
    let descs = all_descriptors();
    assert!(
        descs.len() >= 100,
        "expected >= 100 autotune points, got {}",
        descs.len()
    );
    assert_eq!(descs.len(), 108);

    let keys: HashSet<&str> = descs.iter().map(|d| d.key).collect();
    assert_eq!(keys.len(), descs.len(), "duplicate autotune keys found");

    let domains: HashSet<TuningDomain> = descs.iter().map(|d| d.domain).collect();
    for expected in TuningDomain::all() {
        assert!(
            domains.contains(expected),
            "missing autotune domain {:?}",
            expected
        );
    }

    let cadence = descriptor_by_key("autotune.heartbeat_cadence").expect("cadence descriptor");
    assert_eq!(cadence.domain, TuningDomain::Autotune);
    assert!(cadence.live_mutable);
}

#[test]
fn every_descriptor_round_trips_and_enforces_bounds() {
    let mut cfg = TuningConfig::default();
    for desc in all_descriptors() {
        let current = cfg
            .get_value(desc.key)
            .unwrap_or_else(|| panic!("missing get_value for {}", desc.key));

        match (desc.bounds, current) {
            (TunableBounds::UintRange { min, max }, TunableValue::Uint(v)) => {
                assert!(
                    (min..=max).contains(&v),
                    "default out of range for {}",
                    desc.key
                );
                cfg.set_value(desc.key, TunableValue::Uint(min)).unwrap();
                assert_eq!(cfg.get_value(desc.key), Some(TunableValue::Uint(min)));
                cfg.set_value(desc.key, TunableValue::Uint(max)).unwrap();
                assert_eq!(cfg.get_value(desc.key), Some(TunableValue::Uint(max)));
                assert!(
                    cfg.set_value(desc.key, TunableValue::Uint(max + 1))
                        .is_err()
                );
            }
            (TunableBounds::FloatRange { min, max }, TunableValue::Float(v)) => {
                assert!(
                    (min..=max).contains(&v),
                    "default out of range for {}",
                    desc.key
                );
                cfg.set_value(desc.key, TunableValue::Float(min)).unwrap();
                assert!(
                    cfg.set_value(desc.key, TunableValue::Float(max + 1.0))
                        .is_err()
                );
                assert!(
                    cfg.set_value(desc.key, TunableValue::Float(f64::NAN))
                        .is_err()
                );
            }
            (TunableBounds::Bool, TunableValue::Bool(b)) => {
                cfg.set_value(desc.key, TunableValue::Bool(!b)).unwrap();
                assert_eq!(cfg.get_value(desc.key), Some(TunableValue::Bool(!b)));
            }
            other => panic!("type mismatch for {}: {:?}", desc.key, other),
        }
    }

    let json = cfg.to_json().expect("serialize tuning");
    let decoded = TuningConfig::from_json(&json).expect("deserialize tuning");
    assert_eq!(decoded, cfg);
}

#[test]
fn live_store_clamps_corrupted_values_and_updates_atomically() {
    let _g = LIVE_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    reset_tuning();

    let mut cfg = TuningConfig::default();
    cfg.engine.chat_temperature = f64::NAN;
    cfg.memory.bge_max_threads = 999;
    cfg.autotune.heartbeat_cadence = 0;
    install_tuning(cfg);

    let live = current_tuning();
    assert!((live.engine.chat_temperature - 0.7).abs() < 1e-6);
    assert_eq!(live.memory.bge_max_threads, 16);
    assert_eq!(live.autotune.heartbeat_cadence, 1);

    reset_tuning();
    assert_eq!(current_tuning().autotune.heartbeat_cadence, 5);
    assert_eq!(current_tuning().profile_version, CURRENT_PROFILE_VERSION);
    assert!((current_tuning().engine.chat_frequency_penalty - 0.0).abs() < 1e-9);
    assert!((current_tuning().engine.chat_presence_penalty - 0.15).abs() < 1e-9);

    let legacy = TuningConfig::from_json(r#"{"engine":{"chat_temperature":1.15}}"#)
        .expect("legacy unversioned json");
    assert_eq!(legacy.profile_version, 0);
    assert!(legacy.engine.chat_temperature <= 0.95);
    global_telemetry().reset();
}
