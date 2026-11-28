//! The transcript: an ordered log of [`Message`]s, one per conversation
//! (server log, channel, DM, DCC chat).
//!
//! A message is stored as *what it is* — kind, sender, text — not as a
//! pre-rendered line, so a renderer never has to guess a line's kind from
//! its leading characters (wrong whenever the text itself starts with
//! `***`, `[` or `-`), and stored data carries no column width or
//! timestamp format baked in.
//!
//! The kind is decided once, by the code that *knows* it, at creation time;
//! rendering is a pure function of the stored structure. See
//! `crate::format::style_message`.

use std::collections::HashSet;
use std::sync::Arc;

use serde::{Deserialize, Serialize};

pub mod rows;

/// Scrollback cap shared by every transcript kind: oldest messages are
/// dropped past this, bounding memory and per-frame line count.
pub const MAX_TRANSCRIPT_LINES: usize = 5000;

/// How large the interned-nick pool may get before it's swept for entries
/// no message references. A transcript can't hold more distinct nicks than
/// messages, so much past this fraction of the cap is accumulated garbage.
const NICK_POOL_SOFT_CAP: usize = MAX_TRANSCRIPT_LINES / 8;

/// An interned nickname: one allocation per distinct nick in a transcript
/// rather than one per message.
pub type Nick = Arc<str>;

/// What a transcript entry is, decided at creation rather than re-derived
/// from its text when drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum MessageKind {
    /// Someone said something: rendered `<nick> text`.
    Chat,
    /// A CTCP ACTION (`/me`): rendered `* nick text`.
    Action,
    /// The body is the whole `-nick- text` form the server numerics/notice
    /// handling already produce.
    Notice,
    /// join/part/quit/kick/mode/topic change. Body excludes the `*** `
    /// marker, which is a rendering choice.
    Event,
    /// A client-generated status line, body in `[tag] rest` form.
    Status,
    Motd,
    /// A raw or unclassified server line, shown verbatim.
    Raw,
}

/// One entry in a transcript.
#[derive(Clone, Debug, PartialEq)]
pub struct Message {
    /// Unix seconds: the IRCv3 `server-time` tag when sent, else arrival
    /// time — so a bouncer's replayed scrollback keeps its original
    /// timestamps instead of landing all at connect time.
    pub at: i64,
    pub kind: MessageKind,
    /// Sender, for [`MessageKind::Chat`]/[`MessageKind::Action`] and for an
    /// [`MessageKind::Event`] whose body leads with a nick (see
    /// [`Transcript::push_line_with_nick`]). `None` otherwise.
    pub source: Option<Nick>,
    /// mIRC codes intact, no padding/timestamp/marker — the renderer's job.
    pub body: Box<str>,
}

impl Message {
    /// Rendered back to the plain-text form the transcript used to store,
    /// without a timestamp — for a plain-text consumer (log export, test
    /// assertion); a styling frontend renders from the structure instead.
    pub fn text(&self) -> String {
        match self.kind {
            MessageKind::Chat => match &self.source {
                Some(n) => format!("<{n}> {}", self.body),
                None => self.body.to_string(),
            },
            MessageKind::Action => match &self.source {
                Some(n) => format!("* {n} {}", self.body),
                None => format!("* {}", self.body),
            },
            MessageKind::Event => format!("*** {}", self.body),
            MessageKind::Notice | MessageKind::Status | MessageKind::Motd | MessageKind::Raw => {
                self.body.to_string()
            }
        }
    }
}

/// How much of a transcript has been read; unread is whatever was appended
/// since.
///
/// Also carries `dropped`: entries the scrollback cap discarded from the
/// front. `dropped + len` is the total ever appended, a count that only
/// grows (unlike `len`, which saturates at [`MAX_TRANSCRIPT_LINES`] and
/// isn't a stable index once entries fall off). A windowed-access API (an
/// FFI facade handing a UI a `[first..first+count]` slice) needs exactly
/// this: a revision that only goes up, plus the absolute index of the
/// first held entry.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReadCursor {
    read: usize,
    dropped: u64,
}

impl ReadCursor {
    /// A cursor that already considers `total` entries read (e.g. a
    /// transcript seeded with a status line that shouldn't count as unread
    /// the moment the tab is created).
    pub fn at(total: usize) -> Self {
        Self {
            read: total,
            dropped: 0,
        }
    }

    pub fn unread(&self, total: usize) -> usize {
        total.saturating_sub(self.read)
    }

    pub fn mark_read(&mut self, total: usize) {
        self.read = total;
    }

    pub fn dropped(&self) -> u64 {
        self.dropped
    }

    /// The absolute, cap-stable position of the read cursor: `dropped +
    /// read`. Unlike [`ReadCursor::unread`], needs no `total` — depends
    /// only on where the already-seen boundary currently sits.
    pub fn read_abs(&self) -> u64 {
        self.dropped + self.read as u64
    }

    /// Total entries ever appended: a monotonically increasing revision,
    /// and the absolute index one past the last held entry (so the first
    /// held entry's absolute index is [`ReadCursor::dropped`]).
    pub fn total_ever(&self, len: usize) -> u64 {
        self.dropped + len as u64
    }

    /// `n` already-counted entries were just dropped from the front, so the
    /// read position moves back the same amount to keep unread unchanged.
    fn shift_back(&mut self, n: usize) {
        self.read = self.read.saturating_sub(n);
        self.dropped += n as u64;
    }
}

/// An ordered log of [`Message`]s with a read cursor and a scrollback cap.
#[derive(Clone, Debug, Default)]
pub struct Transcript {
    /// A `VecDeque`, not `Vec`: once at [`MAX_TRANSCRIPT_LINES`], every push
    /// drops one entry off the front — a `Vec` would memmove the remaining
    /// ~5,000 entries down each time, megabytes/sec on a busy channel.
    msgs: std::collections::VecDeque<Message>,
    read: ReadCursor,
    /// Interning pool for [`Message::source`]. Per transcript, not per
    /// session, so pushing never threads a session-wide pool through.
    nicks: HashSet<Nick>,
    /// A smaller scrollback cap, so a test can reach the cap in a few
    /// dozen messages rather than [`MAX_TRANSCRIPT_LINES`].
    #[cfg(test)]
    cap: Option<usize>,
}

impl Transcript {
    /// An empty transcript that drops from the front past `cap` messages.
    #[cfg(test)]
    pub(crate) fn with_cap(cap: usize) -> Self {
        Self {
            cap: Some(cap),
            ..Self::default()
        }
    }

    fn cap(&self) -> usize {
        #[cfg(test)]
        if let Some(cap) = self.cap {
            return cap;
        }
        MAX_TRANSCRIPT_LINES
    }

    /// Rebuild from persisted structured entries. Restored history is
    /// always considered read — context, not fresh activity, after a
    /// restart or rejoin.
    pub fn from_messages_read(messages: impl IntoIterator<Item = Message>) -> Self {
        let mut t = Self::default();
        for mut msg in messages {
            if let Some(nick) = msg.source.as_deref().map(str::to_owned) {
                msg.source = Some(t.nick(&nick));
            }
            t.push(msg);
        }
        t.mark_read();
        t
    }

    /// Seeded with `first` already marked read — for a tab whose opening
    /// status line shouldn't count as unread activity.
    pub fn seeded(first: Message) -> Self {
        let mut t = Self::default();
        t.push(first);
        t.mark_read();
        t
    }

    pub fn len(&self) -> usize {
        self.msgs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.msgs.is_empty()
    }

    pub fn get(&self, i: usize) -> Option<&Message> {
        self.msgs.get(i)
    }

    pub fn first(&self) -> Option<&Message> {
        self.msgs.front()
    }

    pub fn last(&self) -> Option<&Message> {
        self.msgs.back()
    }

    pub fn iter(&self) -> impl Iterator<Item = &Message> {
        self.msgs.iter()
    }

    /// Every entry rendered to plain text — see [`Message::text`].
    pub fn iter_text(&self) -> impl Iterator<Item = String> + '_ {
        self.msgs.iter().map(Message::text)
    }

    /// Drop interned nicks no message refers to any more.
    ///
    /// The pool only ever grows, so a nick stayed alive long after its last
    /// message fell off the front — a slow, unbounded leak on a long-lived
    /// channel. An `Arc` with strong count 1 is held only by the pool
    /// itself. Checked only once the pool is large relative to scrollback,
    /// so the scan is rare.
    fn prune_nicks(&mut self) {
        if self.nicks.len() <= NICK_POOL_SOFT_CAP {
            return;
        }
        self.nicks.retain(|n| Arc::strong_count(n) > 1);
    }

    /// The interned form of `nick`, allocating only the first time this
    /// transcript sees it.
    fn nick(&mut self, nick: &str) -> Nick {
        if let Some(existing) = self.nicks.get(nick) {
            return existing.clone();
        }
        let n: Nick = Arc::from(nick);
        self.nicks.insert(n.clone());
        n
    }

    /// Append an entry, enforcing the scrollback cap and keeping the read
    /// cursor in step so already-read history falling off the front is
    /// never recounted as unread.
    pub fn push(&mut self, msg: Message) {
        self.msgs.push_back(msg);
        if self.msgs.len() > self.cap() {
            let excess = self.msgs.len() - self.cap();
            self.msgs.drain(..excess);
            self.read.shift_back(excess);
            self.prune_nicks();
        }
    }

    /// `<nick> text` — someone said something.
    pub fn chat(&mut self, at: i64, nick: &str, text: &str) {
        let source = Some(self.nick(nick));
        self.push(Message {
            at,
            kind: MessageKind::Chat,
            source,
            body: text.into(),
        });
    }

    /// `* nick text` — a CTCP ACTION.
    pub fn action(&mut self, at: i64, nick: &str, text: &str) {
        let source = Some(self.nick(nick));
        self.push(Message {
            at,
            kind: MessageKind::Action,
            source,
            body: text.into(),
        });
    }

    /// A server event. `body` must NOT carry a leading `*** ` — applied
    /// when the entry is rendered.
    pub fn event(&mut self, at: i64, body: impl Into<Box<str>>) {
        self.push(Message {
            at,
            kind: MessageKind::Event,
            source: None,
            body: body.into(),
        });
    }

    /// A pre-formatted line whose kind is inferred from its leading
    /// characters.
    ///
    /// This is how the client's own generated lines (`*** …`, `[error] …`)
    /// enter a transcript: the code building them already commits to a
    /// shape, so reading it back is safe. NOT safe for text from another
    /// user — a message starting with `***` would misread as a server
    /// event — so chat/actions go through [`Transcript::chat`]/
    /// [`Transcript::action`], which never guess.
    pub fn push_line(&mut self, line: String) {
        self.push(classify(now_secs(), line));
    }

    /// [`Transcript::push_line`], but `line`'s `*** ` marker is immediately
    /// followed by `nick` — recorded as the event's structured `source` so
    /// a frontend can attach a click region to just that nick. A no-op on
    /// `source` if `line` doesn't classify as an event.
    pub fn push_line_with_nick(&mut self, nick: &str, line: String) {
        let mut msg = classify(now_secs(), line);
        if msg.kind == MessageKind::Event {
            msg.source = Some(self.nick(nick));
        }
        self.push(msg);
    }

    /// [`Transcript::push_line`] at an explicit timestamp.
    pub fn push_line_at(&mut self, at: i64, line: String) {
        self.push(classify(at, line));
    }

    /// Append a routed [`Entry`] at `at`.
    pub fn append(&mut self, at: i64, entry: &Entry) {
        match entry {
            Entry::Chat { nick, text } => self.chat(at, nick, text),
            Entry::Action { nick, text } => self.action(at, nick, text),
            Entry::Line(l) => self.push_line_at(at, l.clone()),
        }
    }

    pub fn unread(&self) -> usize {
        self.read.unread(self.msgs.len())
    }

    pub fn mark_read(&mut self) {
        let total = self.msgs.len();
        self.read.mark_read(total);
    }

    pub fn dropped(&self) -> u64 {
        self.read.dropped()
    }

    pub fn total_ever(&self) -> u64 {
        self.read.total_ever(self.msgs.len())
    }

    /// The absolute, cap-stable position of the read cursor — see
    /// [`ReadCursor::read_abs`]. Used by a grouped transcript's "New
    /// messages" divider, which must remember where reading *started* even
    /// though `mark_read` runs every frame for the active tab (`IrcApp::tick`)
    /// and so keeps `unread()` at zero from the instant a tab opens.
    pub fn read_abs(&self) -> u64 {
        self.read.read_abs()
    }
}

/// A transcript entry decided but not yet placed.
///
/// Routing works out *what* an incoming line is before *where* it goes (a
/// channel, a DM, a new DM tab, the server log), so the decisions are
/// separated: this carries the first, [`Transcript::append`] applies it to
/// whichever transcript wins.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Chat {
        nick: String,
        text: String,
    },
    Action {
        nick: String,
        text: String,
    },
    /// A client-generated line, classified by its marker — see
    /// [`Transcript::push_line`].
    Line(String),
}

/// Classify a pre-formatted client-generated line into a [`Message`],
/// moving the marker out of the stored body where there is one.
fn classify(at: i64, line: String) -> Message {
    let msg = |kind, body: &str| Message {
        at,
        kind,
        source: None,
        body: body.into(),
    };
    if let Some(rest) = line.strip_prefix("*** ") {
        msg(MessageKind::Event, rest)
    } else if line.starts_with('[') && line.contains(']') {
        msg(MessageKind::Status, &line)
    } else if line.starts_with('-') {
        msg(MessageKind::Notice, &line)
    } else {
        msg(MessageKind::Raw, &line)
    }
}

pub fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chat_keeps_the_nick_out_of_the_body() {
        let mut t = Transcript::default();
        t.chat(100, "alice", "hello there");
        let m = t.last().unwrap();
        assert_eq!(m.kind, MessageKind::Chat);
        assert_eq!(m.source.as_deref(), Some("alice"));
        assert_eq!(&*m.body, "hello there");
        assert_eq!(m.at, 100);
        assert_eq!(m.text(), "<alice> hello there");
    }

    #[test]
    fn a_message_starting_with_a_marker_is_still_chat() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "*** not actually an event");
        t.chat(0, "bob", "[not a tag] hi");
        t.chat(0, "carol", "-not a notice-");
        assert!(t.iter().all(|m| m.kind == MessageKind::Chat));
        assert_eq!(
            t.iter().map(|m| m.text()).collect::<Vec<_>>(),
            vec![
                "<alice> *** not actually an event",
                "<bob> [not a tag] hi",
                "<carol> -not a notice-",
            ]
        );
    }

    #[test]
    fn generated_lines_classify_by_their_marker() {
        let mut t = Transcript::default();
        t.push_line("*** alice has joined #test".into());
        t.push_line("[error] something went wrong".into());
        t.push_line("-serv- a notice".into());
        t.push_line("some raw numeric text".into());
        let kinds: Vec<MessageKind> = t.iter().map(|m| m.kind).collect();
        assert_eq!(
            kinds,
            vec![
                MessageKind::Event,
                MessageKind::Status,
                MessageKind::Notice,
                MessageKind::Raw,
            ]
        );
        assert_eq!(&*t.get(0).unwrap().body, "alice has joined #test");
        assert_eq!(t.get(0).unwrap().text(), "*** alice has joined #test");
    }

    #[test]
    fn nicks_are_interned_across_messages() {
        let mut t = Transcript::default();
        for i in 0..50 {
            t.chat(0, "alice", &format!("message {i}"));
        }
        let first = t.get(0).unwrap().source.clone().unwrap();
        for m in t.iter() {
            assert!(Arc::ptr_eq(&first, m.source.as_ref().unwrap()));
        }
    }

    #[test]
    fn scrollback_is_capped_and_unread_survives_the_drop() {
        let mut t = Transcript::default();
        for i in 0..MAX_TRANSCRIPT_LINES {
            t.chat(0, "alice", &format!("line {i}"));
        }
        t.mark_read();
        assert_eq!(t.unread(), 0);

        for i in 0..10 {
            t.chat(0, "bob", &format!("new {i}"));
        }
        assert_eq!(t.len(), MAX_TRANSCRIPT_LINES);
        assert_eq!(t.unread(), 10);
        assert_eq!(t.dropped(), 10);
        assert_eq!(t.total_ever(), MAX_TRANSCRIPT_LINES as u64 + 10);
        assert_eq!(t.first().unwrap().text(), "<alice> line 10");
    }

    #[test]
    fn the_nick_pool_drops_nicks_no_message_refers_to() {
        let mut t = Transcript::default();
        for i in 0..(NICK_POOL_SOFT_CAP * 2) {
            t.chat(0, &format!("passerby{i}"), "hello");
        }
        for i in 0..MAX_TRANSCRIPT_LINES {
            t.chat(0, "regular", &format!("{i}"));
        }
        assert!(
            t.nicks.len() <= NICK_POOL_SOFT_CAP + 1,
            "pool held {} nicks after every passer-by scrolled away",
            t.nicks.len()
        );
        assert!(t.nicks.iter().any(|n| &**n == "regular"));
        let first = t.first().unwrap().source.clone().unwrap();
        let last = t.last().unwrap().source.clone().unwrap();
        assert!(Arc::ptr_eq(&first, &last), "interning must still hold");
    }

    #[test]
    fn a_seeded_transcript_starts_read() {
        let t = Transcript::seeded(Message {
            at: 0,
            kind: MessageKind::Event,
            source: None,
            body: "waiting for connection".into(),
        });
        assert_eq!(t.len(), 1);
        assert_eq!(t.unread(), 0, "an opening status line is not unread news");
    }

    #[test]
    fn total_ever_only_grows() {
        let mut t = Transcript::default();
        let mut last = 0;
        for i in 0..(MAX_TRANSCRIPT_LINES + 100) {
            t.chat(0, "alice", &format!("{i}"));
            let now = t.total_ever();
            assert!(now > last, "total_ever went backwards at {i}");
            last = now;
        }
        assert_eq!(t.total_ever() - t.dropped(), t.len() as u64);
    }
}
