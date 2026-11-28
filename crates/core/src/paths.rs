//! Where this process stores its data.
//!
//! 0xchat can run portable: `config.json` and `downloads/` next to the
//! executable, so copying the folder to a USB stick carries the whole
//! install. The Windows package ships in that mode. It has to be asked for,
//! though: a writable executable folder alone (`~/.cargo/bin`,
//! `/opt/homebrew/bin`) is no sign the user wants a plaintext password
//! stored there.
//!
//! [`data_dir`] is the executable's folder when it holds a
//! [`PORTABLE_MARKER`] or an existing `config.json`, and the platform's own
//! config directory otherwise.
//! Decided once per process; a frontend can pre-empt it via
//! [`set_data_dir`] — required on mobile, since an iOS app bundle is
//! read-only and `current_exe()` points inside it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Set this to put the data directory wherever you like. Intended for
/// packaging (a distro build pointing at a sandbox) and for tests.
pub const DATA_DIR_ENV: &str = "OXCHAT_DATA_DIR";

/// A file with this name next to the executable turns on portable mode —
/// keeps "put it on a USB stick" working on every OS.
pub const PORTABLE_MARKER: &str = "portable.txt";

/// The application's directory name inside a platform config directory.
const APP_DIR_NAME: &str = "0xchat";

static DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Set the data directory. First call wins; later calls are ignored and
/// return `false` so a frontend can assert it won a race it expected to win.
pub fn set_data_dir(dir: impl Into<PathBuf>) -> bool {
    DATA_DIR.set(dir.into()).is_ok()
}

/// The directory `config.json` and `downloads/` live in.
///
/// Resolved on first use ([`resolve_data_dir`]) if the frontend never
/// called [`set_data_dir`], so nothing has to be initialized to run the
/// engine — headless tests and embeddings included.
pub fn data_dir() -> &'static Path {
    DATA_DIR.get_or_init(resolve_data_dir)
}

/// `<data dir>/<name>`.
pub fn in_data_dir(name: &str) -> PathBuf {
    data_dir().join(name)
}

/// Where DCC transfers are written by default. Portable mode keeps
/// `<data dir>/downloads`; otherwise the platform's own Downloads
/// folder, where an installed app's user expects received files.
pub fn default_downloads_dir() -> PathBuf {
    if is_portable() {
        return in_data_dir("downloads");
    }
    os_downloads_dir().unwrap_or_else(|| in_data_dir("downloads"))
}

/// Whether the resolved data directory is the executable's own directory,
/// i.e. this is running as a portable install.
pub fn is_portable() -> bool {
    match exe_dir() {
        Some(dir) => data_dir() == dir,
        None => false,
    }
}

/// The facts [`choose_data_dir`] needs about the environment.
///
/// Gathered separately from the decision so the policy is unit-testable
/// against synthetic inputs — `data_dir` is a process-global `OnceLock`, so
/// a test going through the real resolver could only observe whichever
/// value won the race first.
#[derive(Debug, Clone, Default)]
struct DataDirFacts {
    /// The directory holding the running executable, if it could be found.
    exe_dir: Option<PathBuf>,
    /// An explicit override from [`DATA_DIR_ENV`].
    override_dir: Option<PathBuf>,
    /// A [`PORTABLE_MARKER`] file sits next to the executable.
    portable_marker: bool,
    /// A `config.json` sits next to the executable: a portable install from
    /// before the marker was required.
    exe_dir_has_config: bool,
    /// The executable's directory can actually be written to.
    exe_dir_writable: bool,
    /// Inside a macOS `.app` bundle, signed — must not be written to even
    /// when permissions would allow it.
    in_app_bundle: bool,
    /// The platform's per-user configuration directory for this app.
    os_config_dir: Option<PathBuf>,
}

/// Pick the data directory from `facts`.
fn choose_data_dir(facts: &DataDirFacts) -> Option<PathBuf> {
    // 1. An explicit override always wins.
    if let Some(dir) = &facts.override_dir {
        return Some(dir.clone());
    }
    // 2. A portable marker forces portable mode, even on macOS/Linux.
    if facts.portable_marker {
        if let Some(dir) = &facts.exe_dir {
            return Some(dir.clone());
        }
    }
    // 3. an install already running portable (from before the marker was
    //    required) keeps finding its config
    if facts.exe_dir_has_config && facts.exe_dir_writable && !facts.in_app_bundle {
        if let Some(dir) = &facts.exe_dir {
            return Some(dir.clone());
        }
    }
    // 4. Otherwise the platform's own config directory.
    if let Some(dir) = &facts.os_config_dir {
        return Some(dir.clone());
    }
    // 5. fall back to the exe directory if known, for a stable path
    facts.exe_dir.clone()
}

/// Gather the environment facts and pick a directory, creating it if needed.
fn resolve_data_dir() -> PathBuf {
    let exe_dir = exe_dir();
    let facts = DataDirFacts {
        portable_marker: exe_dir
            .as_ref()
            .is_some_and(|d| d.join(PORTABLE_MARKER).exists()),
        exe_dir_has_config: exe_dir
            .as_ref()
            .is_some_and(|d| d.join("config.json").is_file()),
        exe_dir_writable: exe_dir.as_deref().is_some_and(dir_is_writable),
        in_app_bundle: exe_dir.as_deref().is_some_and(in_macos_app_bundle),
        override_dir: std::env::var_os(DATA_DIR_ENV)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from),
        os_config_dir: os_config_dir(),
        exe_dir,
    };
    // last resort: current directory, never ideal but keeps the app running
    let dir = choose_data_dir(&facts).unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir); // usually missing on first run
    dir
}

/// The directory holding the running executable.
fn exe_dir() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    exe.parent().map(Path::to_path_buf)
}

/// Whether `dir` can be written to, tested by actually writing.
///
/// Permission bits aren't the whole story — a read-only mount, a full disk,
/// or (Windows) a `Program Files` directory subject to registry/file
/// virtualisation can all look writable and then fail the save.
fn dir_is_writable(dir: &Path) -> bool {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let probe = dir.join(format!(".0xchat-write-probe-{nanos}"));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// Whether `dir` is inside a macOS `.app` bundle — code-signed; writing
/// into it invalidates the signature, and isn't permitted at all for a
/// translocated or App Store install.
fn in_macos_app_bundle(dir: &Path) -> bool {
    dir.ancestors()
        .any(|a| a.extension().is_some_and(|e| e.eq_ignore_ascii_case("app")))
}

/// The platform's per-user configuration directory for this app.
fn os_config_dir() -> Option<PathBuf> {
    let base = if cfg!(target_os = "windows") {
        non_empty_var("APPDATA") // roaming, follows a domain user's profile
    } else if cfg!(target_os = "macos") {
        home_dir().map(|h| h.join("Library").join("Application Support"))
    } else {
        non_empty_var("XDG_CONFIG_HOME").or_else(|| home_dir().map(|h| h.join(".config")))
    };
    base.map(|b| b.join(APP_DIR_NAME))
}

/// The platform's Downloads folder, when one can be identified.
fn os_downloads_dir() -> Option<PathBuf> {
    if cfg!(target_os = "windows") {
        // no env var points at Downloads (it's a relocatable Known Folder),
        // but the profile-relative default is right for most installs
        return home_dir().map(|h| h.join("Downloads"));
    }
    // XDG_DOWNLOAD_DIR (xdg-user-dirs on Linux); macOS has no such variable
    non_empty_var("XDG_DOWNLOAD_DIR").or_else(|| home_dir().map(|h| h.join("Downloads")))
}

/// The user's home directory.
fn home_dir() -> Option<PathBuf> {
    if let Some(h) = non_empty_var("HOME") {
        return Some(h);
    }
    if cfg!(target_os = "windows") {
        if let Some(p) = non_empty_var("USERPROFILE") {
            return Some(p);
        }
        // drive+path pair from older Windows setups
        let drive = std::env::var_os("HOMEDRIVE")?;
        let path = std::env::var_os("HOMEPATH")?;
        let mut joined = drive;
        joined.push(path);
        return Some(PathBuf::from(joined));
    }
    None
}

/// An environment variable as a path, treating "set but empty" as unset.
fn non_empty_var(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// Append one line to `crash.log` in the data directory, timestamped. Used
/// by the frontend's panic hook so a vanishing window leaves a trail of
/// *why* behind. Best-effort and infallible — this runs from inside a
/// panic hook, so a logging failure must never itself panic.
pub fn log_crash(detail: &str) {
    use std::io::Write;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(in_data_dir("crash.log"))
    {
        let _ = writeln!(f, "[{now}] {detail}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Can't also assert the value equals the exe directory: `DATA_DIR` is
    /// a process-global `OnceLock` another test may have already
    /// initialized (nondeterministic order), which would make that
    /// flaky. Coverage that `set_data_dir` wins the race belongs in a
    /// separate test binary under `crates/core/tests/`.
    #[test]
    fn data_dir_defaults_to_something_when_unset() {
        assert!(!data_dir().as_os_str().is_empty());
    }

    fn facts() -> DataDirFacts {
        DataDirFacts {
            exe_dir: Some(PathBuf::from("/app/bin")),
            os_config_dir: Some(PathBuf::from("/home/u/.config/0xchat")),
            ..Default::default()
        }
    }

    #[test]
    fn a_writable_exe_dir_alone_is_not_portable() {
        // e.g. ~/.cargo/bin: config.json and its password don't belong there
        let f = DataDirFacts {
            exe_dir_writable: true,
            ..facts()
        };
        assert_eq!(
            choose_data_dir(&f),
            Some(PathBuf::from("/home/u/.config/0xchat"))
        );
    }

    #[test]
    fn an_existing_portable_install_stays_portable() {
        let f = DataDirFacts {
            exe_dir_writable: true,
            exe_dir_has_config: true,
            ..facts()
        };
        assert_eq!(choose_data_dir(&f), Some(PathBuf::from("/app/bin")));
    }

    #[test]
    fn an_unwritable_exe_dir_falls_back_to_the_os_config_dir() {
        let f = DataDirFacts {
            exe_dir_writable: false,
            ..facts()
        };
        assert_eq!(
            choose_data_dir(&f),
            Some(PathBuf::from("/home/u/.config/0xchat"))
        );
    }

    #[test]
    fn a_macos_app_bundle_is_never_written_to() {
        let f = DataDirFacts {
            exe_dir_writable: true,
            in_app_bundle: true,
            ..facts()
        };
        assert_eq!(
            choose_data_dir(&f),
            Some(PathBuf::from("/home/u/.config/0xchat"))
        );
    }

    #[test]
    fn the_portable_marker_forces_portable_mode() {
        let f = DataDirFacts {
            portable_marker: true,
            exe_dir_writable: false,
            in_app_bundle: true,
            ..facts()
        };
        assert_eq!(choose_data_dir(&f), Some(PathBuf::from("/app/bin")));
    }

    #[test]
    fn the_env_override_wins_over_everything() {
        let f = DataDirFacts {
            override_dir: Some(PathBuf::from("/sandbox/data")),
            portable_marker: true,
            exe_dir_writable: true,
            ..facts()
        };
        assert_eq!(choose_data_dir(&f), Some(PathBuf::from("/sandbox/data")));
    }

    #[test]
    fn without_an_os_config_dir_it_falls_back_to_the_exe_dir() {
        let f = DataDirFacts {
            exe_dir_writable: false,
            os_config_dir: None,
            ..facts()
        };
        assert_eq!(choose_data_dir(&f), Some(PathBuf::from("/app/bin")));
    }

    #[test]
    fn app_bundle_detection_matches_only_real_bundles() {
        assert!(in_macos_app_bundle(Path::new(
            "/Applications/0xchat.app/Contents/MacOS"
        )));
        assert!(!in_macos_app_bundle(Path::new("/home/user/apps/0xchat")));
        assert!(!in_macos_app_bundle(Path::new("/opt/happy/bin")));
    }

    #[test]
    fn writability_is_probed_by_actually_writing() {
        assert!(dir_is_writable(&std::env::temp_dir()));
        assert!(!dir_is_writable(Path::new(
            "/definitely/not/a/real/directory/0xchat"
        )));
    }
}
