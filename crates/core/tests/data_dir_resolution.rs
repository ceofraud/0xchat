//! `paths::data_dir` resolution, in its own process.
//!
//! `DATA_DIR` is a process-global `OnceLock`, so these cannot live in the lib
//! test binary: whichever test touched it first would fix the value for every
//! other one. A separate integration test binary gets a fresh process.

/// With no override and no frontend call, the resolved directory must be a
/// real, writable place — the property every save depends on.
#[test]
fn the_default_data_dir_is_writable() {
    let dir = oxchat_core::paths::data_dir();
    assert!(dir.is_dir(), "{} should be a directory", dir.display());

    let probe = dir.join(".0xchat-resolution-test");
    std::fs::write(&probe, b"x")
        .unwrap_or_else(|e| panic!("{} should be writable: {e}", dir.display()));
    std::fs::remove_file(&probe).expect("clean up the probe file");
}

/// Cargo runs tests with `OXCHAT_DATA_DIR` pointing into `target/` (see
/// `.cargo/config.toml`), so a test run never writes into the user's real
/// profile — the executable's own folder is no longer used unless the
/// install is portable.
#[test]
fn cargo_keeps_test_data_out_of_the_users_profile() {
    let Some(dir) = std::env::var_os(oxchat_core::paths::DATA_DIR_ENV) else {
        return; // run outside cargo: nothing to check
    };
    assert_eq!(oxchat_core::paths::data_dir(), std::path::Path::new(&dir));
    assert!(!oxchat_core::paths::is_portable());
}
