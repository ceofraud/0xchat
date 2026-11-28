//! Shared crash-safe JSON-file persistence primitives.
//!
//! Settings, channel history and download history have different schemas and
//! lifecycles, but they must all make the same durability promises: a write
//! never exposes a partial file, and malformed existing data is preserved for
//! recovery rather than silently overwritten.

use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Files that exist but could not be read at load time (permissions, a
/// sharing violation, a cloud placeholder that failed to hydrate). The app
/// started from defaults for them, so writing would replace the user's real
/// data with those defaults; [`write_atomically`] refuses instead.
static UNREADABLE: Mutex<Vec<PathBuf>> = Mutex::new(Vec::new());

/// Read a data file's text for loading. `None` means "start from defaults":
/// the file doesn't exist, isn't UTF-8 (quarantined like malformed JSON),
/// or couldn't be read at all — in which case it is also protected from
/// being overwritten for the rest of the run.
pub(crate) fn read_for_load(path: &Path) -> Option<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Some(text),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) if e.kind() == std::io::ErrorKind::InvalidData => {
            quarantine_corrupt(path, &e.to_string());
            None
        }
        Err(e) => {
            crate::paths::log_crash(&format!(
                "data file: {} could not be read ({e}); started from defaults and will not overwrite it",
                path.display()
            ));
            if let Ok(mut unreadable) = UNREADABLE.lock() {
                unreadable.push(path.to_path_buf());
            }
            None
        }
    }
}

/// Write `bytes` to `path` so a reader never observes a partial file.
///
/// Write a sibling temp file, flush it, then rename over the target — the
/// file is always either the old or new value. The temp file is private
/// before publishing so data is never briefly world-readable.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;

    if UNREADABLE
        .lock()
        .is_ok_and(|unreadable| unreadable.iter().any(|p| p == path))
    {
        return Err(std::io::Error::other(format!(
            "{} could not be read at startup, so it is not being overwritten — restart once it is readable",
            path.display()
        )));
    }

    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    let mut name = path.as_os_str().to_os_string();
    name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
    ));
    let tmp = PathBuf::from(name);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&tmp)?;
    let result = (|| {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        // persist the directory entry as well as the file contents on Unix
        #[cfg(unix)]
        std::fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Where [`quarantine_corrupt`] and [`preserve_copy`] put a file: next to
/// it, suffixed with the time.
fn backup_path(path: &Path) -> PathBuf {
    let ts = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let mut backup = path.as_os_str().to_os_string();
    backup.push(format!(".corrupt-{ts}"));
    PathBuf::from(backup)
}

/// Move malformed data aside and record enough context for recovery.
/// Best-effort: if the rename fails, callers still fall back to defaults;
/// replacing a readable but invalid file would be worse. Returns where the
/// file went, if it could be moved.
pub(crate) fn quarantine_corrupt(path: &Path, why: &str) -> Option<PathBuf> {
    let backup = backup_path(path);
    match std::fs::rename(path, &backup) {
        Ok(()) => {
            crate::paths::log_crash(&format!(
                "data file: {} could not be loaded ({why}); moved to {} and started from defaults",
                path.display(),
                backup.display()
            ));
            Some(backup)
        }
        Err(error) => {
            crate::paths::log_crash(&format!(
                "data file: {} could not be loaded ({why}) and could not be moved aside ({error}); started from defaults",
                path.display()
            ));
            None
        }
    }
}

/// Copy a file that loaded only in part, before the next save replaces it,
/// so the fields that were dropped can still be recovered. Returns the copy.
pub(crate) fn preserve_copy(path: &Path, why: &str) -> Option<PathBuf> {
    let backup = backup_path(path);
    match std::fs::copy(path, &backup) {
        Ok(_) => {
            crate::paths::log_crash(&format!(
                "data file: {} was partly unreadable ({why}); the original is saved at {}",
                path.display(),
                backup.display()
            ));
            Some(backup)
        }
        Err(error) => {
            crate::paths::log_crash(&format!(
                "data file: {} was partly unreadable ({why}) and could not be copied ({error})",
                path.display()
            ));
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "durable filesystem latency workload; run in release mode"]
    fn performance_durable_replacement() {
        let dir = std::env::temp_dir().join(format!("0xchat-fsync-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("snapshot.json");
        let bytes = serde_json::to_vec(&vec!["representative history message"; 200_000]).unwrap();
        let mut samples = Vec::new();
        for _ in 0..100 {
            let start = std::time::Instant::now();
            write_atomically(&path, &bytes).unwrap();
            samples.push(start.elapsed());
        }
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        samples.sort();
        eprintln!(
            "100 durable replacements, {} bytes: p50 {:?}, p95 {:?}, p99 {:?}",
            bytes.len(),
            samples[50],
            samples[95],
            samples[99]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn concurrent_replacements_are_complete_and_failed_renames_clean_up() {
        let dir = std::env::temp_dir().join(format!("0xchat-atomic-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("data.json");
        std::thread::scope(|scope| {
            for i in 0..8 {
                let path = &path;
                scope.spawn(move || {
                    write_atomically(path, format!("{{\"value\":{i}}}").as_bytes()).unwrap()
                });
            }
        });
        let value: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
        assert!(value["value"].as_u64().unwrap() < 8);
        assert!(write_atomically(&dir, b"cannot replace a directory").is_err());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
