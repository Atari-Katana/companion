//! Pre-fix reproduction tests for ISS-006 (`AppConfig::load_or_default` bare relative path).

use std::path::Path;
use std::sync::Mutex;

use companion_core::AppConfig;

static CWD_LOCK: Mutex<()> = Mutex::new(());

struct CwdGuard(std::path::PathBuf);

impl Drop for CwdGuard {
    fn drop(&mut self) {
        let _ = std::env::set_current_dir(&self.0);
    }
}

#[test]
fn repro_iss006_load_or_default_bare_relative_path_in_cwd() {
    let _lock = CWD_LOCK.lock().expect("cwd lock");
    let orig = std::env::current_dir().expect("get cwd");
    let tmp = tempfile::tempdir().expect("tempdir");
    std::env::set_current_dir(tmp.path()).expect("set cwd");
    let _guard = CwdGuard(orig);

    let cfg = AppConfig::load_or_default(Path::new("bare_cfg.toml"))
        .expect("load_or_default should succeed for bare relative filename in CWD");
    assert_eq!(cfg.engine.base_url, "http://127.0.0.1:1234");
    assert!(tmp.path().join("bare_cfg.toml").exists());

    let empty_err = cfg
        .save_to_path(Path::new(""))
        .expect_err("empty path rejected");
    assert!(matches!(
        empty_err,
        companion_core::CoreError::InvalidConfig(_)
    ));
}
