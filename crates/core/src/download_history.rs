//! Durable record of files received over DCC/XDCC (Settings > Files "Keep a
//! record of downloaded files"), so a repeat request for a pack can be
//! recognized before it's downloaded again — see the duplicate check in
//! `IrcApp::request_xdcc_pack`.
//!
//! Like `channel_history`, lives in its own file rather than `config.json`:
//! grows on a different cadence (one entry per finished download) and is
//! off by default, an activity log rather than a connection setting.

use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

const FORMAT_VERSION: u8 = 1;

/// One completed incoming transfer.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DownloadRecord {
    pub filename: String,
    pub size: u64,
    pub peer: String,
    pub path: String,
    /// Unix seconds the transfer finished.
    pub at: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct SavedHistory {
    #[serde(default)]
    version: u8,
    #[serde(default)]
    downloads: Vec<DownloadRecord>,
}

/// The write-only form borrows the live records — an owned `SavedHistory`
/// would clone every filename, peer and path right before an atomic write,
/// substantial avoidable work on the UI thread at the 5,000-record cap.
#[derive(Serialize)]
struct SavedHistoryRef<'a> {
    version: u8,
    downloads: &'a [DownloadRecord],
}

/// How many completed downloads are kept; oldest dropped above this — an
/// activity log, not an archive, mirrors `channel_history`'s bound.
const MAX_RECORDS: usize = 5000;

/// The in-memory representation of the durable download-history file.
#[derive(Clone, Default)]
pub struct DownloadHistoryStore {
    downloads: Arc<Vec<DownloadRecord>>,
    dirty: bool,
    revision: u64,
}

impl DownloadHistoryStore {
    /// Load from disk, or start empty when the setting is off. Not reading
    /// the file at all when disabled means toggling the setting off and
    /// back on in the same run behaves like a fresh install.
    pub fn load(enabled: bool) -> Self {
        if !enabled {
            return Self::default();
        }
        let path = Self::path();
        let Some(text) = crate::persistence::jsonfile::read_for_load(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<SavedHistory>(&text) {
            Ok(saved) if saved.version == FORMAT_VERSION => Self {
                downloads: Arc::new(saved.downloads),
                revision: 0,
                dirty: false,
            },
            // e.g. written by a newer version: keep it for that version
            Ok(saved) => {
                let why = format!("unsupported format version {}", saved.version);
                crate::persistence::jsonfile::quarantine_corrupt(&path, &why);
                Self::default()
            }
            Err(error) => {
                crate::persistence::jsonfile::quarantine_corrupt(&path, &error.to_string());
                Self::default()
            }
        }
    }

    pub fn path() -> PathBuf {
        crate::paths::in_data_dir("download-history.json")
    }

    /// Whether a file with this name has already been downloaded,
    /// case-insensitively — "haven't I already got this pack", not a
    /// filesystem fact (unlike the name a download is saved under).
    pub fn contains(&self, filename: &str) -> bool {
        self.downloads
            .iter()
            .any(|d| d.filename.eq_ignore_ascii_case(filename))
    }

    /// Record a finished download in memory only — the caller
    /// (`IrcApp::tick`) calls `save_if_dirty` afterward, so a completed
    /// transfer never blocks the DCC event drain on a disk write, and this
    /// stays safe to call from a test.
    pub fn record(&mut self, filename: String, size: u64, peer: String, path: String) {
        if self.downloads.len() >= MAX_RECORDS {
            Arc::make_mut(&mut self.downloads).remove(0);
        }
        Arc::make_mut(&mut self.downloads).push(DownloadRecord {
            filename,
            size,
            peer,
            path,
            at: crate::transcript::now_secs(),
        });
        self.dirty = true;
        self.revision += 1;
    }

    pub(crate) fn revision(&self) -> u64 {
        self.revision
    }

    pub(crate) fn acknowledge(&mut self, revision: u64) {
        if self.revision == revision {
            self.dirty = false;
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Write through when enabled and dirty, mirroring
    /// `ChannelHistoryStore::save_if_dirty`. Left dirty on a write failure
    /// so the next debounced call retries.
    pub fn save_if_dirty(&mut self, enabled: bool) -> std::io::Result<()> {
        if !enabled || !self.dirty {
            return Ok(());
        }
        let json = serde_json::to_vec_pretty(&SavedHistoryRef {
            version: FORMAT_VERSION,
            downloads: &self.downloads,
        })
        .map_err(std::io::Error::other)?;
        crate::persistence::jsonfile::write_atomically(&Self::path(), &json)?;
        self.dirty = false;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn acknowledgement_cannot_erase_a_newer_download() {
        let mut store = DownloadHistoryStore::default();
        store.record("a".into(), 1, "bot".into(), "a".into());
        let snapshot = store.clone();
        store.record("b".into(), 1, "bot".into(), "b".into());
        store.acknowledge(snapshot.revision());
        assert!(store.is_dirty());
        assert!(!snapshot.contains("b"));
        store.acknowledge(store.revision());
        assert!(!store.is_dirty());
    }

    #[test]
    fn a_fresh_store_contains_nothing() {
        let store = DownloadHistoryStore::default();
        assert!(!store.contains("pack.zip"));
    }

    #[test]
    fn recorded_downloads_are_found_case_insensitively() {
        let mut store = DownloadHistoryStore::default();
        store.record(
            "Movie.mkv".into(),
            123,
            "bot".into(),
            "/tmp/Movie.mkv".into(),
        );
        assert!(store.contains("movie.mkv"));
        assert!(store.contains("MOVIE.MKV"));
        assert!(!store.contains("other.mkv"));
    }

    #[test]
    fn the_record_cap_evicts_the_oldest_entry() {
        let mut store = DownloadHistoryStore::default();
        for i in 0..MAX_RECORDS {
            store.record(format!("f{i}.bin"), 1, "bot".into(), "/tmp".into());
        }
        assert!(store.contains("f0.bin"));
        store.record("new.bin".into(), 1, "bot".into(), "/tmp".into());
        assert!(!store.contains("f0.bin"), "the oldest entry was evicted");
        assert!(store.contains("f1.bin"));
        assert!(store.contains("new.bin"));
        assert_eq!(store.downloads.len(), MAX_RECORDS);
    }

    #[test]
    fn loading_while_disabled_never_touches_disk() {
        // asserts the observable contract only: a disabled load is
        // indistinguishable from a fresh store
        let store = DownloadHistoryStore::load(false);
        assert!(!store.contains("anything"));
        assert_eq!(store.downloads.len(), 0);
    }
}
