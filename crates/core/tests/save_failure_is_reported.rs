//! An unwritable data directory must be *visible*, not silent.
//!
//! In its own process because `paths::DATA_DIR` is a `OnceLock`: the first
//! test to resolve it fixes the value for the whole binary, so the override
//! has to be set before anything else touches it.

use oxchat_core::app::IrcApp;

/// Point the data directory at a path that cannot be created on any
/// platform — a child of a regular file — so every write fails.
fn wedge_data_dir() -> std::path::PathBuf {
    let mut file = std::env::temp_dir();
    file.push(format!("0xchat-not-a-dir-{}", std::process::id()));
    std::fs::write(&file, b"regular file").expect("create the blocking file");
    let dir = file.join("config");
    std::env::set_var(oxchat_core::paths::DATA_DIR_ENV, &dir);
    file
}

fn log_lines(app: &IrcApp) -> Vec<String> {
    app.sessions[0].log.iter_text().collect()
}

#[test]
fn a_failed_settings_save_is_reported_once_not_never_and_not_every_time() {
    let blocking_file = wedge_data_dir();

    let mut app = IrcApp::for_test();
    let before = log_lines(&app).len();

    // The quiet path writes on exit (identity, servers, geometry, connected
    // list) — losing that silently is the bug this guards.
    app.save_settings_quiet();
    assert!(!app.flush_persistence(std::time::Duration::from_secs(2)));
    let after_first = log_lines(&app);
    let reported: Vec<&String> = after_first
        .iter()
        .skip(before)
        .filter(|l| l.contains("[config] save failed"))
        .collect();
    assert_eq!(
        reported.len(),
        1,
        "a failed save must be reported exactly once, got: {after_first:?}"
    );
    assert!(
        app.status.starts_with("Save failed:"),
        "the status bar should show the failure, got {:?}",
        app.status
    );

    // Identity fields save on every keystroke — must not repeat at typing speed.
    for _ in 0..20 {
        app.save_settings_quiet();
        assert!(!app.flush_persistence(std::time::Duration::from_secs(2)));
    }
    let repeats = log_lines(&app)
        .iter()
        .filter(|l| l.contains("[config] save failed"))
        .count();
    assert_eq!(repeats, 1, "the same failure must not be reported again");

    let _ = std::fs::remove_file(&blocking_file);
}
