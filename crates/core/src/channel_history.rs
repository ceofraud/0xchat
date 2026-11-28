//! Durable, bounded channel scrollback.
//!
//! Connection settings belong in `config.json`; conversation history grows
//! on a different cadence, so it lives in its own atomically-written file.
//! The store keeps structured messages rather than rendered strings so
//! timestamps, themes and mIRC formatting keep working after restoration.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::model::Channel;
use crate::transcript::{Message, MessageKind, Transcript};

const FORMAT_VERSION: u8 = 1;

/// Channel names are folded under rfc1459 for the store key, whatever the
/// server advertises. The advertised casemapping isn't known yet when a
/// reconnect's rejoin restores history (`005` arrives after `001`), so a
/// key folded under it would differ between capture and restore for any
/// name with `[]\~`. rfc1459 folds a superset of the other mappings, so
/// two names it merges are never two channels the server tells apart.
const KEY_CASEMAPPING: u8 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct SavedMessage {
    at: i64,
    kind: MessageKind,
    source: Option<Arc<str>>,
    body: Arc<str>,
}

impl From<&Message> for SavedMessage {
    fn from(message: &Message) -> Self {
        Self {
            at: message.at,
            kind: message.kind,
            source: message.source.clone(),
            body: Arc::from(&*message.body),
        }
    }
}

impl From<SavedMessage> for Message {
    fn from(message: SavedMessage) -> Self {
        Self {
            at: message.at,
            kind: message.kind,
            source: message.source,
            body: message.body.to_string().into_boxed_str(),
        }
    }
}

#[derive(Default, Deserialize)]
struct SavedHistory {
    version: u8,
    /// `<server key>\n<case-folded channel>` -> chronological entries.
    channels: HashMap<String, Vec<SavedMessage>>,
}

/// The serialize half of [`SavedHistory`], borrowing a store snapshot.
///
/// Writing through an owned `SavedHistory` meant `channels:
/// self.channels.clone()` — a deep clone of every channel's whole message
/// vector, two `String`s per message, built solely to hand to `serde_json`
/// and drop. Ten active channels at the default 1000-message cap is
/// ~20,000 allocations per save, on a debounce that fires whenever anyone
/// is talking.
struct SavedHistoryRef<'a> {
    version: u8,
    channels: &'a HashMap<String, Entry>,
}

impl serde::Serialize for SavedHistoryRef<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeStruct;
        // Entry carries bookkeeping the file format doesn't; only its
        // messages are written, so the on-disk shape matches what
        // SavedHistory reads back byte-for-byte.
        struct ChannelsRef<'a>(&'a HashMap<String, Entry>);
        impl serde::Serialize for ChannelsRef<'_> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.collect_map(self.0.iter().map(|(k, e)| (k, &e.messages)))
            }
        }
        let mut st = s.serialize_struct("SavedHistory", 2)?;
        st.serialize_field("version", &self.version)?;
        st.serialize_field("channels", &ChannelsRef(self.channels))?;
        st.end()
    }
}

/// One channel's stored scrollback plus the bookkeeping that keeps
/// captures incremental and the store bounded. Neither field is persisted.
#[derive(Clone, Default)]
struct Entry {
    messages: Arc<Vec<SavedMessage>>,
    /// The [`Transcript::total_ever`] these messages end at.
    ///
    /// Lets [`ChannelHistoryStore::capture`] append only what's new instead
    /// of rebuilding the vector. Seeded on load from the stored length,
    /// which is exactly what a restored transcript's `total_ever` will be
    /// — so reopening a channel captures nothing.
    stored_total: u64,
    /// Monotonic write counter, for eviction order.
    last_write: u64,
}

/// The in-memory representation of the durable history file.
#[derive(Clone, Default)]
pub struct ChannelHistoryStore {
    channels: HashMap<String, Entry>,
    /// Increments on every capture, so the least recently written channel
    /// is identifiable without storing timestamps.
    write_seq: u64,
    dirty: bool,
}

/// How many channels keep durable history.
///
/// The store used to grow without limit — every channel ever joined
/// stayed in memory and in `channel-history.json` for good. Above this
/// cap the least recently written channels are dropped.
const MAX_CHANNELS: usize = 200;

impl ChannelHistoryStore {
    pub fn load(enabled: bool) -> Self {
        if !enabled {
            return Self::default();
        }
        let path = Self::path();
        let Some(text) = crate::persistence::jsonfile::read_for_load(&path) else {
            return Self::default();
        };
        Self::parse(&text).unwrap_or_else(|why| {
            crate::persistence::jsonfile::quarantine_corrupt(&path, &why);
            Self::default()
        })
    }

    /// The store a history file holds, or why it can't be read. Any JSON
    /// layout reads: files up to 0.1.0 were pretty-printed, later ones
    /// are compact.
    fn parse(text: &str) -> Result<Self, String> {
        let saved = match serde_json::from_str::<SavedHistory>(text) {
            Ok(saved) if saved.version == FORMAT_VERSION => saved,
            // e.g. written by a newer version: keep it for that version
            Ok(saved) => return Err(format!("unsupported format version {}", saved.version)),
            Err(error) => return Err(error.to_string()),
        };
        // stored_total seeded from the stored length: exactly the
        // total_ever a restored transcript reports, so the first capture
        // after reopening a channel sees nothing new
        Ok(Self {
            channels: saved
                .channels
                .into_iter()
                .map(|(k, messages)| {
                    let stored_total = messages.len() as u64;
                    (
                        k,
                        Entry {
                            messages: Arc::new(messages),
                            stored_total,
                            last_write: 0,
                        },
                    )
                })
                .collect(),
            write_seq: 0,
            dirty: false,
        })
    }

    pub fn path() -> PathBuf {
        crate::paths::in_data_dir("channel-history.json")
    }

    /// Bring one channel's saved scrollback up to date with `transcript`,
    /// keeping at most `limit` of the newest messages.
    ///
    /// Appends only what's arrived since the last capture. It used to
    /// rebuild the entire stored vector every time — mapping up to `limit`
    /// messages through `SavedMessage::from` (two allocations each) and
    /// only *then* checking whether anything changed. At the default limit
    /// of 1000 that was ~2,000 allocations to record one new line, per
    /// channel, per tick.
    pub fn capture(
        &mut self,
        server_key: &str,
        channel: &str,
        transcript: &Transcript,
        limit: usize,
    ) {
        let key = Self::key(server_key, channel, KEY_CASEMAPPING);
        let total = transcript.total_ever();
        let seq = self.write_seq + 1;
        let entry = self.channels.entry(key).or_default();

        // nothing new: the common case by far, must not allocate
        if entry.stored_total == total && entry.messages.len() <= limit {
            return;
        }

        let new_count = total.saturating_sub(entry.stored_total);
        let appendable = entry.stored_total > 0
            && new_count > 0
            && new_count <= transcript.len() as u64
            && entry.messages.len() <= limit;

        if appendable {
            let start = transcript.len() - new_count as usize;
            Arc::make_mut(&mut entry.messages)
                .extend(transcript.iter().skip(start).map(SavedMessage::from));
        } else {
            // first capture, a lowered limit, or a gap too large to bridge
            // (the transcript dropped messages we never stored): rebuild
            let start = transcript.len().saturating_sub(limit);
            let rebuilt: Vec<SavedMessage> = transcript
                .iter()
                .skip(start)
                .map(SavedMessage::from)
                .collect();
            if same_messages(&entry.messages, &rebuilt) {
                // byte-identical, nothing to write — but record we're in
                // step, or every later tick repeats this work
                entry.stored_total = total;
                return;
            }
            entry.messages = Arc::new(rebuilt);
        }

        if entry.messages.len() > limit {
            let excess = entry.messages.len() - limit;
            Arc::make_mut(&mut entry.messages).drain(..excess);
        }
        entry.stored_total = total;
        entry.last_write = seq;
        self.write_seq = seq;
        self.dirty = true;
        self.evict_over_cap();
    }

    /// Drop the least recently written channels once past [`MAX_CHANNELS`].
    fn evict_over_cap(&mut self) {
        if self.channels.len() <= MAX_CHANNELS {
            return;
        }
        let mut order: Vec<(u64, String)> = self
            .channels
            .iter()
            .map(|(k, e)| (e.last_write, k.clone()))
            .collect();
        order.sort_unstable();
        for (_, key) in order.into_iter().take(self.channels.len() - MAX_CHANNELS) {
            self.channels.remove(&key);
        }
    }

    /// Restore the saved transcript for a just-created channel, marked
    /// read by `Transcript::from_messages_read`.
    pub fn restore(&self, server_key: &str, channel: &str, limit: usize) -> Option<Transcript> {
        // history saved before the key folding was fixed used whatever
        // casemapping the server had advertised at the time
        let entry = [KEY_CASEMAPPING, 0, 2]
            .into_iter()
            .find_map(|mode| self.channels.get(&Self::key(server_key, channel, mode)))?;
        let start = entry.messages.len().saturating_sub(limit);
        Some(Transcript::from_messages_read(
            entry.messages[start..].iter().cloned().map(Message::from),
        ))
    }

    pub fn save_if_dirty(&mut self, enabled: bool) -> std::io::Result<()> {
        if !enabled || !self.dirty {
            return Ok(());
        }
        // compact: nobody reads this file by hand, and pretty-printing
        // made each rewrite of up to 200,000 messages much larger
        let json = serde_json::to_vec(&SavedHistoryRef {
            version: FORMAT_VERSION,
            channels: &self.channels,
        })
        .map_err(std::io::Error::other)?;
        crate::persistence::jsonfile::write_atomically(&Self::path(), &json)?;
        self.dirty = false;
        Ok(())
    }

    pub(crate) fn revision(&self) -> u64 {
        self.write_seq
    }

    pub(crate) fn acknowledge(&mut self, revision: u64) {
        if self.write_seq == revision {
            self.dirty = false;
        }
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn capture_channel(&mut self, server_key: &str, channel: &Channel, limit: usize) {
        self.capture(server_key, &channel.name, &channel.transcript, limit);
    }

    /// The store key for `channel` on `server_key`, its name folded under
    /// casemapping `mode` (see [`KEY_CASEMAPPING`]).
    fn key(server_key: &str, channel: &str, mode: u8) -> String {
        format!("{server_key}\n{}", crate::format::fold_str(channel, mode))
    }
}

fn same_messages(left: &[SavedMessage], right: &[SavedMessage]) -> bool {
    left.len() == right.len()
        && left.iter().zip(right).all(|(a, b)| {
            a.at == b.at && a.kind == b.kind && a.source == b.source && a.body == b.body
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_does_not_change_and_old_ack_keeps_new_data_dirty() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        transcript.chat(1, "alice", "first");
        store.capture("srv", "#c", &transcript, 100);
        let snapshot = store.clone();
        let revision = store.revision();
        transcript.chat(2, "alice", "second");
        store.capture("srv", "#c", &transcript, 100);
        store.acknowledge(revision);
        assert!(store.is_dirty());
        assert_eq!(snapshot.restore("srv", "#c", 100).unwrap().len(), 1);
        assert_eq!(store.restore("srv", "#c", 100).unwrap().len(), 2);
        store.acknowledge(store.revision());
        assert!(!store.is_dirty());
    }

    #[test]
    fn keys_ignore_the_servers_casemapping() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        transcript.chat(1, "alice", "hi");
        store.capture("srv", "#A[b]", &transcript, 100);
        assert!(store.restore("srv", "#a{B}", 100).is_some());
    }

    #[test]
    fn history_keyed_under_an_older_folding_still_restores() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        transcript.chat(1, "alice", "hi");
        store.capture("srv", "#A[b]", &transcript, 100);
        // as an older build keyed it under an ASCII casemapping
        let entry = store
            .channels
            .remove(&ChannelHistoryStore::key("srv", "#A[b]", KEY_CASEMAPPING))
            .unwrap();
        store
            .channels
            .insert(ChannelHistoryStore::key("srv", "#A[b]", 0), entry);
        assert!(store.restore("srv", "#A[b]", 100).is_some());
    }

    #[test]
    fn restore_keeps_structured_messages_and_marks_them_read() {
        let mut transcript = Transcript::default();
        transcript.chat(10, "alice", "\u{3}4red\u{3}");
        transcript.event(11, "alice joined");
        let mut store = ChannelHistoryStore::default();
        store.capture("irc.example:6697", "#chat", &transcript, 1000);

        let restored = store
            .restore("irc.example:6697", "#chat", 1000)
            .expect("saved transcript");
        assert_eq!(restored.len(), 2);
        assert_eq!(restored.unread(), 0);
        assert_eq!(restored.get(0).unwrap().source.as_deref(), Some("alice"));
        assert_eq!(restored.get(1).unwrap().kind, MessageKind::Event);
    }

    #[test]
    fn capture_keeps_newest_requested_messages() {
        let mut transcript = Transcript::default();
        for i in 0..4 {
            transcript.chat(i, "alice", &format!("{i}"));
        }
        let mut store = ChannelHistoryStore::default();
        store.capture("server", "#x", &transcript, 2);
        let restored = store.restore("server", "#x", 2).unwrap();
        assert_eq!(
            restored.iter_text().collect::<Vec<_>>(),
            ["<alice> 2", "<alice> 3"]
        );
    }

    #[test]
    fn incremental_capture_matches_a_full_rebuild() {
        let mut incremental = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        for i in 0..250 {
            transcript.chat(i, "alice", &format!("line {i}"));
            incremental.capture("srv", "#c", &transcript, 100); // every line, as tick does
        }

        let mut rebuilt = ChannelHistoryStore::default();
        rebuilt.capture("srv", "#c", &transcript, 100);

        let a =
            &incremental.channels[&ChannelHistoryStore::key("srv", "#c", KEY_CASEMAPPING)].messages;
        let b = &rebuilt.channels[&ChannelHistoryStore::key("srv", "#c", KEY_CASEMAPPING)].messages;
        assert_eq!(a.len(), 100, "the limit still bounds the stored vector");
        assert!(same_messages(a, b), "incremental and rebuilt must agree");
    }

    #[test]
    fn an_unchanged_transcript_captures_nothing() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        transcript.chat(1, "alice", "hello");
        store.capture("srv", "#c", &transcript, 100);
        assert!(store.is_dirty());
        store.save_if_dirty(false).unwrap(); // disabled: just clears nothing
        store.dirty = false;

        for _ in 0..50 {
            store.capture("srv", "#c", &transcript, 100);
        }
        assert!(
            !store.is_dirty(),
            "a no-op capture must not dirty the store"
        );
    }

    #[test]
    fn a_restored_channel_is_not_recaptured() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        for i in 0..20 {
            transcript.chat(i, "alice", &format!("{i}"));
        }
        store.capture("srv", "#c", &transcript, 100);

        // simulate a restart: reload the entry the way load does, then restore
        let messages = store.channels[&ChannelHistoryStore::key("srv", "#c", KEY_CASEMAPPING)]
            .messages
            .clone();
        let stored_total = messages.len() as u64;
        let mut reloaded = ChannelHistoryStore::default();
        reloaded.channels.insert(
            ChannelHistoryStore::key("srv", "#c", KEY_CASEMAPPING),
            Entry {
                messages,
                stored_total,
                last_write: 0,
            },
        );
        let restored = reloaded.restore("srv", "#c", 100).expect("restored");

        reloaded.capture("srv", "#c", &restored, 100);
        assert!(
            !reloaded.is_dirty(),
            "reopening a channel must not rewrite its history"
        );
    }

    #[test]
    fn the_store_evicts_least_recently_written_channels() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        transcript.chat(0, "alice", "hi");
        for i in 0..(MAX_CHANNELS + 25) {
            store.capture("srv", &format!("#c{i}"), &transcript, 10);
        }
        assert_eq!(store.channels.len(), MAX_CHANNELS, "the cap holds");
        assert!(store.restore("srv", "#c0", 10).is_none());
        assert!(store.restore("srv", "#c24", 10).is_none());
        assert!(store.restore("srv", "#c25", 10).is_some());
        assert!(store
            .restore("srv", &format!("#c{}", MAX_CHANNELS + 24), 10)
            .is_some());
    }

    #[test]
    fn the_file_format_round_trips_through_the_borrowing_serializer() {
        let mut store = ChannelHistoryStore::default();
        let mut transcript = Transcript::default();
        transcript.chat(10, "alice", "\u{3}4red\u{3}");
        transcript.event(11, "alice joined");
        store.capture("irc.example:6697", "#chat", &transcript, 1000);

        let json = serde_json::to_vec(&SavedHistoryRef {
            version: FORMAT_VERSION,
            channels: &store.channels,
        })
        .expect("serialize");
        let back: SavedHistory = serde_json::from_slice(&json).expect("deserialize");
        assert_eq!(back.version, FORMAT_VERSION);
        let key = ChannelHistoryStore::key("irc.example:6697", "#chat", KEY_CASEMAPPING);
        assert!(same_messages(
            &back.channels[&key],
            &store.channels[&key].messages
        ));
    }

    /// Exactly what 0.1.0 wrote (`serde_json::to_vec_pretty`).
    #[test]
    fn a_pretty_printed_file_from_0_1_0_still_loads() {
        let text = r##"{
  "version": 1,
  "channels": {
    "irc.example:6697\n#chat": [
      {
        "at": 10,
        "kind": "Chat",
        "source": "alice",
        "body": "\u00034red\u0003"
      },
      {
        "at": 11,
        "kind": "Event",
        "source": null,
        "body": "alice joined"
      }
    ]
  }
}"##;
        let store = ChannelHistoryStore::parse(text).expect("loads");
        let restored = store.restore("irc.example:6697", "#chat", 1000).unwrap();
        assert_eq!(restored.len(), 2);
        assert_eq!(restored.get(0).unwrap().source.as_deref(), Some("alice"));
        assert_eq!(&*restored.get(0).unwrap().body, "\u{3}4red\u{3}");
        assert_eq!(restored.get(1).unwrap().kind, MessageKind::Event);
        assert!(!store.is_dirty());

        assert!(
            ChannelHistoryStore::parse(&text.replace("\"version\": 1", "\"version\": 9"))
                .is_err_and(|why| why.contains("version 9"))
        );
    }

    #[test]
    #[ignore = "file size workload; run in release mode"]
    fn performance_history_file_size() {
        let mut store = ChannelHistoryStore::default();
        for c in 0..MAX_CHANNELS {
            let mut transcript = Transcript::default();
            for i in 0..1000 {
                transcript.chat(
                    1_790_000_000 + i,
                    &format!("user{}", i % 40),
                    "a typical line of channel chat, about this long, with a link https://example.org",
                );
            }
            store.capture(
                "irc.example:6697",
                &format!("#channel{c}"),
                &transcript,
                1000,
            );
        }
        let saved = SavedHistoryRef {
            version: FORMAT_VERSION,
            channels: &store.channels,
        };
        let start = std::time::Instant::now();
        let pretty = serde_json::to_vec_pretty(&saved).unwrap();
        let pretty_time = start.elapsed();
        let start = std::time::Instant::now();
        let compact = serde_json::to_vec(&saved).unwrap();
        let compact_time = start.elapsed();
        eprintln!(
            "channel history, {MAX_CHANNELS} channels x 1,000 lines: pretty {} bytes in {pretty_time:?}, compact {} bytes in {compact_time:?}",
            pretty.len(),
            compact.len()
        );
    }
}
