//! Grouping a [`Transcript`]'s messages into transcript-view rows.
//!
//! A "modern" transcript renders more than one row for some messages (a
//! `Head` plus its `Cont`s share one author group), fewer for others (a run
//! of join/part events collapses into one summary), plus rows for no
//! message at all (day/unread dividers). This module is the pure,
//! framework-agnostic half: deciding *which* rows a transcript produces. A
//! frontend's own virtualized cache (`ui-egui`'s `TranscriptLayoutCache`)
//! owns *how* those rows get laid out and drawn — this crate has no egui
//! dependency.
//!
//! `Classic` density renders through this same [`RowModel`], with a builder
//! that emits one [`Row::Flat`] per message (today's output, byte for
//! byte), so there's one virtualization path to maintain, not two.

use std::collections::HashSet;

use crate::config::TranscriptDensity;
use crate::transcript::{Message, MessageKind, Transcript};

/// A single author group is capped at this many messages even within the
/// grouping window — otherwise one person flooding a channel produces one
/// arbitrarily long headerless block with no nickname to right-click.
const MAX_GROUP_MSGS: usize = 64;

/// Where a long author group splits: before a message whose absolute index
/// is a multiple of this, once the group already holds at least this many.
/// That keeps every group under [`MAX_GROUP_MSGS`] (at most `2 * SPLIT -
/// 1`). Splitting at absolute indices rather than every `MAX_GROUP_MSGS`
/// messages from the group's start matters at the scrollback cap: counted
/// from the start, one person flooding a channel would shift every split
/// point each time a message fell off the front, and
/// [`RowModel::drop_front`] could reuse none of the rows after it.
const GROUP_SPLIT: usize = MAX_GROUP_MSGS / 2;

/// The local calendar day a timestamp falls on, as a day-number bucket
/// (unix seconds / 86,400, viewer's UTC offset applied first) — two
/// messages are "the same day" exactly when this matches. The number
/// itself carries no meaning beyond equality/ordering.
pub fn local_day(at: i64, utc_offset_secs: i32) -> i64 {
    (at + utc_offset_secs as i64).div_euclid(86_400)
}

/// Whether a message kind ever groups under an author header (`Head`/
/// `Cont`) — everything else always renders as [`Row::Flat`].
pub fn groupable(kind: MessageKind) -> bool {
    matches!(kind, MessageKind::Chat | MessageKind::Action)
}

/// Whether a message kind can be folded into a collapsed [`Row::EventRun`].
pub fn collapsible(kind: MessageKind) -> bool {
    kind == MessageKind::Event
}

/// A short summary of a collapsed [`Row::EventRun`], e.g. `"3 joined · 1
/// left"`. Classifies each body by the exact phrasing
/// `session::numerics::handle_membership_event` generates (`"*** "` already
/// stripped), falling back to a plain "N other" for anything unfamiliar so
/// an unrecognized numeric never produces an empty or misleading summary.
pub fn summarize_events<'a>(bodies: impl Iterator<Item = &'a str>) -> String {
    let (mut joined, mut left, mut quit, mut kicked, mut killed, mut renamed, mut other) =
        (0u32, 0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
    for b in bodies {
        if b.contains(" joined") {
            joined += 1;
        } else if b.contains(" left") {
            left += 1;
        } else if b.contains(" quit") {
            quit += 1;
        } else if b.contains(" was kicked") {
            kicked += 1;
        } else if b.contains(" was killed") {
            killed += 1;
        } else if b.contains(" is now known as") {
            renamed += 1;
        } else {
            other += 1;
        }
    }
    [
        (joined, "joined"),
        (left, "left"),
        (quit, "quit"),
        (kicked, "kicked"),
        (killed, "killed"),
        (renamed, "renamed"),
        (other, "other"),
    ]
    .into_iter()
    .filter(|&(n, _)| n > 0)
    .map(|(n, label)| format!("{n} {label}"))
    .collect::<Vec<_>>()
    .join(" · ")
}

/// Everything that decides how one transcript's messages group into rows.
/// Compared as a whole by [`RowModel::drift`] — any field changing means
/// every cached row/height/job is stale, like a font or width change
/// invalidating a frontend's layout cache.
#[derive(Clone, Debug, PartialEq)]
pub struct GroupOpts {
    pub density: TranscriptDensity,
    /// Day boundaries use `at + utc_offset_secs`, matching `format::format_time`.
    pub utc_offset_secs: i32,
    /// Two consecutive messages from the same author group only if no more
    /// than this many seconds apart (RECOMMENDED: 300).
    pub group_window_secs: i64,
    /// Our own nick, already case-folded — hoisted out of the per-message
    /// mention check so building a row folds it once, not once per message.
    /// Empty means "never highlight a mention" (no identity configured yet).
    pub me_folded: String,
    /// RFC 2812 §2.2 CASEMAPPING mode: 0 = ascii, 1 = rfc1459, 2 =
    /// strict-rfc1459.
    pub casemapping: u8,
    /// The absolute transcript index (`Transcript::dropped() + i`, stable
    /// across a scrollback-cap drop) immediately before which the "New
    /// messages" divider renders, or `None`. See [`Transcript::read_abs`].
    pub unread_mark: Option<u64>,
}

/// One row of a grouped (or Classic) transcript view.
///
/// `msg` indices are relative to the [`Transcript`] a [`RowModel`] was
/// built from, never absolute. [`RowModel::abs`] converts a row to the
/// absolute, never-reused message index a frontend should key a widget id
/// by, since a relative index shifts under a scrollback-cap drop.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Row {
    /// The first message of an author group: nick, time, then its own body.
    Head { msg: u32, mention: bool },
    /// A later message of the same group: body only, no repeated nick.
    Cont { msg: u32, mention: bool },
    /// Exactly `style_message`'s own output — every row in `Classic`
    /// density, and any kind that never groups in `Modern`.
    Flat { msg: u32, mention: bool },
    /// The local day of `msg` differs from the message before it.
    DayDivider { msg: u32 },
    /// "New messages", immediately before `msg`.
    UnreadDivider { msg: u32 },
    /// A collapsed run of consecutive `Event` messages covering
    /// `[msg, msg + len)`. Click to expand into individual `Flat` rows.
    EventRun { msg: u32, len: u32 },
}

impl Row {
    /// The first message this row draws (or, for a divider, sits above).
    pub fn msg(self) -> usize {
        match self {
            Row::Head { msg, .. }
            | Row::Cont { msg, .. }
            | Row::Flat { msg, .. }
            | Row::DayDivider { msg }
            | Row::UnreadDivider { msg }
            | Row::EventRun { msg, .. } => msg as usize,
        }
    }

    /// How many messages this row consumes: `len` for an `EventRun`, 0 for
    /// a divider, 1 otherwise. `RowModel::rebuild`'s coverage invariant is
    /// that every source message is covered by exactly one row — see
    /// `rows_cover_every_message_exactly_once`, its only caller.
    #[cfg(test)]
    pub(crate) fn span(self) -> usize {
        match self {
            Row::DayDivider { .. } | Row::UnreadDivider { .. } => 0,
            Row::EventRun { len, .. } => len as usize,
            Row::Head { .. } | Row::Cont { .. } | Row::Flat { .. } => 1,
        }
    }

    /// Whether this message mentions the viewer's own nick — `false` for a
    /// divider or a run, neither of which draws a single message's text.
    pub fn mention(self) -> bool {
        match self {
            Row::Head { mention, .. } | Row::Cont { mention, .. } | Row::Flat { mention, .. } => {
                mention
            }
            Row::DayDivider { .. } | Row::UnreadDivider { .. } | Row::EventRun { .. } => false,
        }
    }
}

/// Why a cached [`RowModel`] no longer matches the transcript it was built
/// from — see [`RowModel::drift`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drift {
    /// Nothing changed; the cached rows are still correct.
    None,
    /// The transcript only grew — [`RowModel::append`] can extend the
    /// existing rows instead of rebuilding from scratch.
    Appended,
    /// The scrollback cap dropped messages off the front, and the
    /// transcript may also have grown — [`RowModel::drop_front`] can patch
    /// the front of the existing rows, then [`RowModel::append`] the rest.
    FrontDropped,
    /// An options change, a different transcript, or this model was never
    /// built — [`RowModel::rebuild`] is required.
    Rebuild,
}

/// What [`RowModel::drop_front`] changed at the front of the row list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FrontPatch {
    /// Rows removed from the front: those of the dropped messages, plus
    /// those rebuilt below.
    pub removed: usize,
    /// Rows rebuilt in their place, now the first rows of the list.
    pub reinserted: usize,
}

/// The derived row list for one transcript, plus what it was built from.
#[derive(Clone, Debug, Default)]
pub struct RowModel {
    rows: Vec<Row>,
    /// `transcript.dropped()` when this was built — added to a `Row`'s
    /// relative `msg` to get its absolute, never-reused message index.
    first_abs: u64,
    /// `transcript.total_ever()` when this was built.
    built_at: u64,
    opts: Option<GroupOpts>,
}

impl RowModel {
    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    /// Only a test predicate — the frontends check `rows()` directly.
    #[cfg(test)]
    pub(crate) fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The absolute, never-reused message index `row` draws — the right
    /// key for a widget id, since a relative `Row::msg()` shifts the
    /// moment the scrollback cap drops entries from the front.
    pub fn abs(&self, row: Row) -> u64 {
        self.first_abs + row.msg() as u64
    }

    /// Why this model no longer matches `t`/`opts` (or does).
    pub fn drift(&self, t: &Transcript, opts: &GroupOpts) -> Drift {
        // total_ever and dropped only grow for a given transcript, so
        // either going backwards means this cache entry belongs to a
        // DIFFERENT transcript now rendering under the same id (tab
        // closed, slot reused)
        if self.opts.as_ref() != Some(opts)
            || t.total_ever() < self.built_at
            || t.dropped() < self.first_abs
        {
            return Drift::Rebuild;
        }
        if t.dropped() > self.first_abs {
            Drift::FrontDropped
        } else if t.total_ever() > self.built_at {
            Drift::Appended
        } else {
            Drift::None
        }
    }

    /// Rebuild every row from scratch. O(transcript length) — bounded since
    /// the transcript is capped at `MAX_TRANSCRIPT_LINES`; paid on an
    /// options change, the first build, or a front-drop `drop_front`
    /// couldn't patch.
    pub fn rebuild(&mut self, t: &Transcript, opts: &GroupOpts, expanded: &HashSet<u64>) {
        self.rows.clear();
        self.first_abs = t.dropped();
        self.built_at = t.total_ever();
        self.opts = Some(opts.clone());
        build_rows_from(t, opts, expanded, self.first_abs, 0, None, &mut self.rows);
    }

    /// Extend a model whose transcript has only grown (`Drift::Appended`) —
    /// cheaper than [`RowModel::rebuild`] for the common case (a channel
    /// below the scrollback cap).
    ///
    /// Returns the row index of the first changed row: the first row of
    /// the last structure, rebuilt in case the new messages extend it (a
    /// collapsed run that grew keeps its index but not its content), or
    /// the first newly appended row. A caller's per-row height/job cache
    /// should discard from that index onward.
    pub fn append(&mut self, t: &Transcript, opts: &GroupOpts, expanded: &HashSet<u64>) -> usize {
        debug_assert_eq!(
            self.opts.as_ref(),
            Some(opts),
            "append requires Drift::Appended, which already checked opts match"
        );
        debug_assert_eq!(
            self.first_abs,
            t.dropped(),
            "append requires Drift::Appended, which already checked first_abs match"
        );
        // total_ever and first_abs are both cap-stable, so their
        // difference is exactly the message count already accounted for
        let old_len = (self.built_at - self.first_abs) as usize;

        // only the last structure (group, run, flat row) can grow: rewind
        // to its first row, dividers included, and build it again
        let modern = opts.density != TranscriptDensity::Classic;
        let rewrite_from = (0..self.rows.len()).rev().find(|&r| {
            (r == 0 || self.rows[r - 1].msg() != self.rows[r].msg())
                && self.starts_structure(r, t, 0, modern)
        });
        let (truncate_at, resume_at) = match rewrite_from {
            Some(r) => (r, self.rows[r].msg()),
            None => (self.rows.len(), old_len),
        };
        self.rows.truncate(truncate_at);
        self.built_at = t.total_ever();
        // the builder is now where it was before resume_at's structure, so
        // prime prev_day from the message before it, as a full build would
        let prev_day = (resume_at > 0)
            .then(|| t.get(resume_at - 1))
            .flatten()
            .map(|m| local_day(m.at, opts.utc_offset_secs));
        build_rows_from(
            t,
            opts,
            expanded,
            self.first_abs,
            resume_at,
            prev_day,
            &mut self.rows,
        );
        truncate_at
    }

    /// Patch a model whose transcript dropped messages off the front
    /// (`Drift::FrontDropped`), instead of rebuilding all of it.
    ///
    /// Only the front can change. Rows are rebuilt from the new first
    /// message, one structure (group, run, flat row) at a time, until one
    /// starts on a message where an existing row's structure also started:
    /// from there on the builder is in the same state it was when it made
    /// the existing rows, so they are kept, re-indexed. Usually that's the
    /// first structure after the one the drop cut into (a group whose head
    /// fell off, a run it shortened), so the work doesn't grow with the
    /// transcript. Messages that arrived since the last build are left for
    /// [`RowModel::append`].
    ///
    /// Returns `None`, with the model unchanged, when no existing row lines
    /// up; the caller rebuilds instead.
    pub fn drop_front(
        &mut self,
        t: &Transcript,
        opts: &GroupOpts,
        expanded: &HashSet<u64>,
    ) -> Option<FrontPatch> {
        debug_assert_eq!(
            self.opts.as_ref(),
            Some(opts),
            "drop_front requires Drift::FrontDropped, which already checked opts match"
        );
        let first_abs = t.dropped();
        let dropped = u32::try_from(first_abs.checked_sub(self.first_abs)?).ok()?;
        // messages the existing rows cover that the transcript still holds
        let covered = usize::try_from(self.built_at.checked_sub(first_abs)?).ok()?;
        let modern = opts.density != TranscriptDensity::Classic;

        let mut front = Vec::new();
        let mut prev_day = None;
        let mut i = 0;
        let mut r = 0;
        let keep_from = loop {
            if i >= covered {
                return None;
            }
            if i > 0 {
                let old = dropped as usize + i;
                while self.rows.get(r).is_some_and(|row| row.msg() < old) {
                    r += 1;
                }
                if self.rows.get(r).is_some_and(|&row| row.msg() == old)
                    && self.starts_structure(r, t, dropped as usize, modern)
                {
                    break r;
                }
            }
            i = build_step(t, opts, expanded, first_abs, i, &mut prev_day, &mut front);
        };

        let reinserted = front.len();
        self.rows.splice(..keep_from, front);
        for row in &mut self.rows[reinserted..] {
            row.shift_back(dropped);
        }
        self.first_abs = first_abs;
        Some(FrontPatch {
            removed: keep_from,
            reinserted,
        })
    }

    /// Whether row `r`, the first row of its message, is also the first
    /// row of the structure `build_step` made there. Every row that is
    /// first for its message is, except a `Cont` and an expanded run's
    /// later `Flat` rows. The rows' `msg` is `dropped` more than the
    /// message's index in `t`.
    fn starts_structure(&self, r: usize, t: &Transcript, dropped: usize, modern: bool) -> bool {
        match self.rows[r] {
            Row::Cont { .. } => false,
            // two event Flats in a row are one expanded run: separate runs
            // are always split by a divider or a message of another kind
            Row::Flat { msg, .. } => {
                let msg = msg as usize;
                let continues_run = modern
                    && r > 0
                    && matches!(self.rows[r - 1], Row::Flat { msg: prev, .. } if prev as usize + 1 == msg)
                    && msg > dropped
                    && [msg - dropped - 1, msg - dropped]
                        .iter()
                        .all(|&k| t.get(k).is_some_and(|m| collapsible(m.kind)));
                !continues_run
            }
            _ => true,
        }
    }
}

impl Row {
    /// Re-index after `n` messages fell off the front of the transcript.
    fn shift_back(&mut self, n: u32) {
        match self {
            Row::Head { msg, .. }
            | Row::Cont { msg, .. }
            | Row::Flat { msg, .. }
            | Row::DayDivider { msg }
            | Row::UnreadDivider { msg }
            | Row::EventRun { msg, .. } => *msg -= n,
        }
    }
}

/// Build rows for `t[start..]`, appending to `out` (already truncated by
/// the caller to wherever `start` resumes from — `rebuild` passes
/// `start: 0` against a cleared `out`; `append` passes its own rewind
/// point). `first_abs` converts a message's relative index to the absolute
/// index `expanded`/`opts.unread_mark` are keyed by. `prev_day` is the
/// local day the row before `out`'s current tail already accounts for
/// (`None` if nothing precedes it) — see `append`'s priming comment for why
/// this can't simply be re-derived from `t.get(start - 1)`.
#[allow(clippy::too_many_arguments)]
fn build_rows_from(
    t: &Transcript,
    opts: &GroupOpts,
    expanded: &HashSet<u64>,
    first_abs: u64,
    start: usize,
    prev_day: Option<i64>,
    out: &mut Vec<Row>,
) {
    let mut prev_day = prev_day;
    let mut i = start;
    while i < t.len() {
        i = build_step(t, opts, expanded, first_abs, i, &mut prev_day, out);
    }
}

/// Build the rows of the one structure that starts at message `i` — an
/// author group, an event run (collapsed or not), or a single flat row,
/// with any dividers in front of it — and return the index of the message
/// after it. `prev_day` is the local day of the message before `i` on the
/// way in, and of the structure's last message on the way out.
#[allow(clippy::too_many_arguments)]
fn build_step(
    t: &Transcript,
    opts: &GroupOpts,
    expanded: &HashSet<u64>,
    first_abs: u64,
    i: usize,
    prev_day: &mut Option<i64>,
    out: &mut Vec<Row>,
) -> usize {
    let len = t.len();
    let msg = t.get(i).expect("i < len");
    let abs = first_abs + i as u64;

    // Classic density is exactly one flat row per message — no dividers
    let modern = opts.density != TranscriptDensity::Classic;

    if modern && opts.unread_mark == Some(abs) {
        out.push(Row::UnreadDivider { msg: i as u32 });
    }

    let day = local_day(msg.at, opts.utc_offset_secs);
    if modern && prev_day.is_some_and(|d| d != day) {
        out.push(Row::DayDivider { msg: i as u32 });
    }
    *prev_day = Some(day);

    if modern && collapsible(msg.kind) {
        let mut j = i + 1;
        while j < len {
            let Some(next) = t.get(j) else { break };
            if !collapsible(next.kind)
                || local_day(next.at, opts.utc_offset_secs) != day
                || opts.unread_mark == Some(first_abs + j as u64)
            {
                break;
            }
            j += 1;
        }
        let run_len = j - i;
        if run_len > 1 && !expanded.contains(&abs) {
            out.push(Row::EventRun {
                msg: i as u32,
                len: run_len as u32,
            });
        } else {
            for k in i..j {
                out.push(Row::Flat {
                    msg: k as u32,
                    mention: false,
                });
            }
        }
        return j;
    }

    if !modern || !groupable(msg.kind) {
        out.push(Row::Flat {
            msg: i as u32,
            mention: mentions_me(msg, opts),
        });
        return i + 1;
    }

    // Modern, groupable: start a new author group at i, absorbing
    // consecutive same-author messages up to the next split point or the
    // unread mark — continues_group already enforces the day boundary
    let mut last = msg;
    let mut group_end = i + 1;
    while group_end < len && group_end - i < MAX_GROUP_MSGS {
        let Some(next) = t.get(group_end) else { break };
        let next_abs = first_abs + group_end as u64;
        let split = group_end - i >= GROUP_SPLIT && next_abs.is_multiple_of(GROUP_SPLIT as u64);
        if split || !continues_group(last, next, opts) || opts.unread_mark == Some(next_abs) {
            break;
        }
        last = next;
        group_end += 1;
    }
    out.push(Row::Head {
        msg: i as u32,
        mention: mentions_me(msg, opts),
    });
    for k in (i + 1)..group_end {
        let m = t.get(k).expect("k < group_end <= len");
        out.push(Row::Cont {
            msg: k as u32,
            mention: mentions_me(m, opts),
        });
    }
    group_end
}

/// Whether `next` continues the same author group as `prev` (its
/// immediately preceding message, not necessarily the group's `Head`).
fn continues_group(prev: &Message, next: &Message, opts: &GroupOpts) -> bool {
    groupable(prev.kind)
        && prev.kind == next.kind
        && match (&prev.source, &next.source) {
            // nicks are interned per transcript, so usually a pointer compare
            (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b) || a == b,
            _ => false,
        }
        // out-of-order server-time (a bouncer replaying history alongside
        // live traffic) breaks the group rather than computing a negative gap
        && next.at >= prev.at
        && next.at - prev.at <= opts.group_window_secs
        // a group must never straddle a day divider, or it'd land between
        // the Head and its Conts, orphaning it
        && local_day(next.at, opts.utc_offset_secs) == local_day(prev.at, opts.utc_offset_secs)
}

/// Whether `nick` (already case-folded) is the viewer's own nick.
fn is_self(nick: &str, me_folded: &str, mode: u8) -> bool {
    nick.chars().count() == me_folded.chars().count()
        && nick
            .chars()
            .map(|c| irc_proto::casemap::fold_char(c, mode))
            .eq(me_folded.chars())
}

/// Whether `msg`'s body mentions the viewer's own nick — a message from the
/// viewer never "mentions" them even if it contains their own nick,
/// matching the background-activity mention check (`session::routing`).
fn mentions_me(msg: &Message, opts: &GroupOpts) -> bool {
    if opts.me_folded.is_empty() || !groupable(msg.kind) {
        return false;
    }
    if msg
        .source
        .as_deref()
        .is_some_and(|n| is_self(n, &opts.me_folded, opts.casemapping))
    {
        return false;
    }
    let plain = irc_proto::mirc::strip_mirc_codes(&msg.body);
    irc_proto::casemap::contains_nick_folded(&plain, &opts.me_folded, opts.casemapping)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(density: TranscriptDensity) -> GroupOpts {
        GroupOpts {
            density,
            utc_offset_secs: 0,
            group_window_secs: 300,
            me_folded: "me".into(),
            casemapping: 0,
            unread_mark: None,
        }
    }

    fn no_expansions() -> HashSet<u64> {
        HashSet::new()
    }

    fn built(t: &Transcript, o: &GroupOpts, exp: &HashSet<u64>) -> RowModel {
        let mut m = RowModel::default();
        m.rebuild(t, o, exp);
        m
    }

    /// A handful of synthetic transcripts exercising every predicate this
    /// module has: same-author bursts, a different author, an action, an
    /// event run, a day crossing, a notice (never groups), and an
    /// out-of-order timestamp (a bouncer replay).
    fn synthetic_transcripts() -> Vec<Transcript> {
        let mut plain = Transcript::default();
        plain.chat(0, "alice", "hi");
        plain.chat(10, "alice", "again");
        plain.chat(20, "bob", "hello");
        plain.action(25, "bob", "waves");
        plain.event(30, "carol has joined #test");
        plain.event(31, "dave has joined #test");
        plain.event(32, "carol has left #test");
        plain.push_line("-notice-: something".into());
        plain.chat(90_000, "alice", "a whole day later"); // crosses a day
        plain.chat(90_001, "eve", "out of order server-time");
        let mut out_of_order = Transcript::default();
        out_of_order.chat(100, "alice", "first");
        out_of_order.chat(50, "alice", "arrived late, timestamped earlier");

        vec![plain, out_of_order, Transcript::default()]
    }

    #[test]
    fn rows_cover_every_message_exactly_once() {
        for density in [TranscriptDensity::Modern, TranscriptDensity::Classic] {
            for t in synthetic_transcripts() {
                let m = built(&t, &opts(density), &no_expansions());
                let mut next = 0usize;
                for row in m.rows() {
                    if row.span() > 0 {
                        assert_eq!(
                            row.msg(),
                            next,
                            "{density:?}: gap or overlap at {row:?} (expected msg {next})"
                        );
                        next += row.span();
                    } else {
                        assert!(
                            row.msg() <= t.len(),
                            "{density:?}: divider names a message past the end"
                        );
                    }
                }
                assert_eq!(
                    next,
                    t.len(),
                    "{density:?}: rows covered {next} of {} messages",
                    t.len()
                );
            }
        }
    }

    #[test]
    fn classic_density_is_one_flat_row_per_message() {
        for t in synthetic_transcripts() {
            let m = built(&t, &opts(TranscriptDensity::Classic), &no_expansions());
            assert_eq!(m.rows().len(), t.len());
            for (i, row) in m.rows().iter().enumerate() {
                assert!(
                    matches!(row, Row::Flat { msg, .. } if *msg as usize == i),
                    "{row:?} at row {i} is not a Flat row for message {i}"
                );
            }
        }
    }

    #[test]
    fn consecutive_same_author_messages_group_under_one_head() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "one");
        t.chat(10, "alice", "two");
        t.chat(20, "bob", "three");
        let m = built(&t, &opts(TranscriptDensity::Modern), &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Head {
                    msg: 0,
                    mention: false
                },
                Row::Cont {
                    msg: 1,
                    mention: false
                },
                Row::Head {
                    msg: 2,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn a_gap_past_the_group_window_starts_a_new_group() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "one");
        t.chat(301, "alice", "too late to group");
        let mut o = opts(TranscriptDensity::Modern);
        o.group_window_secs = 300;
        let m = built(&t, &o, &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Head {
                    msg: 0,
                    mention: false
                },
                Row::Head {
                    msg: 1,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn a_day_boundary_inserts_a_divider_and_breaks_the_group() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "day one");
        t.chat(90_000, "alice", "day two, 25 hours later"); // > 1 day in secs
        let m = built(&t, &opts(TranscriptDensity::Modern), &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Head {
                    msg: 0,
                    mention: false
                },
                Row::DayDivider { msg: 1 },
                Row::Head {
                    msg: 1,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn a_run_of_events_collapses_and_can_be_expanded() {
        let mut t = Transcript::default();
        t.event(0, "alice has joined #test");
        t.event(1, "bob has joined #test");
        t.event(2, "carol has joined #test");
        let collapsed = built(&t, &opts(TranscriptDensity::Modern), &no_expansions());
        assert_eq!(collapsed.rows(), &[Row::EventRun { msg: 0, len: 3 }]);

        let mut expanded = HashSet::new();
        expanded.insert(0); // absolute index of the run's first message
        let opened = built(&t, &opts(TranscriptDensity::Modern), &expanded);
        assert_eq!(
            opened.rows(),
            &[
                Row::Flat {
                    msg: 0,
                    mention: false
                },
                Row::Flat {
                    msg: 1,
                    mention: false
                },
                Row::Flat {
                    msg: 2,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn a_single_event_never_collapses() {
        let mut t = Transcript::default();
        t.event(0, "alice has joined #test");
        t.chat(1, "alice", "hi");
        let m = built(&t, &opts(TranscriptDensity::Modern), &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Flat {
                    msg: 0,
                    mention: false
                },
                Row::Head {
                    msg: 1,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn the_unread_divider_lands_before_the_first_unread_message() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "read");
        t.chat(10, "bob", "unread");
        let mut o = opts(TranscriptDensity::Modern);
        o.unread_mark = Some(1); // absolute index of "unread"
        let m = built(&t, &o, &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Head {
                    msg: 0,
                    mention: false
                },
                Row::UnreadDivider { msg: 1 },
                Row::Head {
                    msg: 1,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn the_unread_divider_forces_the_marked_message_to_head_even_mid_group() {
        // without special-casing, "bob" would extend alice's group (same
        // window, same day) — but the divider must not land inside a
        // headerless Cont run, so the mark forces a fresh Head
        let mut t = Transcript::default();
        t.chat(0, "alice", "one");
        t.chat(10, "alice", "two — this one is unread");
        let mut o = opts(TranscriptDensity::Modern);
        o.unread_mark = Some(1);
        let m = built(&t, &o, &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Head {
                    msg: 0,
                    mention: false
                },
                Row::UnreadDivider { msg: 1 },
                Row::Head {
                    msg: 1,
                    mention: false
                },
            ]
        );
    }

    #[test]
    fn a_stale_unread_mark_past_the_scrollback_draws_no_divider() {
        // unread_mark naming an absolute index BEFORE first_abs (scrolled
        // out of the cap) must not clamp to row 0 — it should just not appear
        let mut t = Transcript::default();
        t.chat(0, "alice", "hi");
        let mut o = opts(TranscriptDensity::Modern);
        o.unread_mark = Some(999); // never matches any abs index here
        let m = built(&t, &o, &no_expansions());
        assert!(!m
            .rows()
            .iter()
            .any(|r| matches!(r, Row::UnreadDivider { .. })));
    }

    #[test]
    fn a_message_mentioning_me_is_flagged_except_when_i_sent_it() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "hey me, you there?");
        t.chat(1, "me", "yes me is right here"); // sent by "me": never flagged
        let m = built(&t, &opts(TranscriptDensity::Modern), &no_expansions());
        assert_eq!(
            m.rows(),
            &[
                Row::Head {
                    msg: 0,
                    mention: true
                },
                Row::Head {
                    msg: 1,
                    mention: false
                },
            ]
        );
    }

    /// Pinned against the exact phrasing
    /// `session::numerics::handle_membership_event` generates — a drift
    /// between the two would silently make every summary read "N other".
    #[test]
    fn summarize_events_recognizes_every_membership_event_phrasing() {
        let bodies = [
            "alice joined",
            "bob left",
            "carol quit (Ping timeout)",
            "dave was kicked by admin (spam)",
            "eve was killed by admin (spam)",
            "frank is now known as frankie",
            "something entirely unrecognized happened",
        ];
        assert_eq!(
            summarize_events(bodies.iter().copied()),
            "1 joined · 1 left · 1 quit · 1 kicked · 1 killed · 1 renamed · 1 other"
        );
    }

    #[test]
    fn an_empty_transcript_has_no_rows() {
        let t = Transcript::default();
        let m = built(&t, &opts(TranscriptDensity::Modern), &no_expansions());
        assert!(m.is_empty());
    }

    #[test]
    fn drift_reports_appended_then_none_then_front_dropped() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "one");
        let o = opts(TranscriptDensity::Modern);
        let mut m = RowModel::default();
        assert_eq!(m.drift(&t, &o), Drift::Rebuild, "never built yet");
        m.rebuild(&t, &o, &no_expansions());
        assert_eq!(m.drift(&t, &o), Drift::None);

        t.chat(1, "alice", "two");
        assert_eq!(m.drift(&t, &o), Drift::Appended);
        m.rebuild(&t, &o, &no_expansions()); // stand-in for `append` here
        assert_eq!(m.drift(&t, &o), Drift::None);

        for i in 0..crate::transcript::MAX_TRANSCRIPT_LINES {
            t.chat(100 + i as i64, "flood", "x");
        }
        assert_eq!(
            m.drift(&t, &o),
            Drift::FrontDropped,
            "the cap dropped the front"
        );

        let mut o2 = o.clone();
        o2.group_window_secs += 1;
        assert_eq!(m.drift(&t, &o2), Drift::Rebuild, "options changed");
        let other = Transcript::default();
        assert_eq!(
            m.drift(&other, &o),
            Drift::Rebuild,
            "a different transcript"
        );
    }

    /// Bring `inc` up to date the way a frontend does. Returns whether a
    /// front-drop was patched rather than rebuilt.
    fn update(inc: &mut RowModel, t: &Transcript, o: &GroupOpts, exp: &HashSet<u64>) -> bool {
        match inc.drift(t, o) {
            Drift::None => false,
            Drift::Appended => {
                inc.append(t, o, exp);
                false
            }
            Drift::FrontDropped => {
                let patched = inc.drop_front(t, o, exp).is_some();
                if !patched {
                    inc.rebuild(t, o, exp);
                } else if inc.drift(t, o) == Drift::Appended {
                    inc.append(t, o, exp);
                }
                patched
            }
            Drift::Rebuild => {
                inc.rebuild(t, o, exp);
                false
            }
        }
    }

    /// Push `steps` batches through a transcript capped at `cap`, and
    /// check after each that the incrementally maintained rows equal a
    /// full rebuild. Returns how many front-drops were patched in place.
    fn check_capped(
        cap: usize,
        steps: usize,
        o: &GroupOpts,
        exp: &HashSet<u64>,
        push: impl Fn(&mut Transcript, usize),
    ) -> usize {
        let mut t = Transcript::with_cap(cap);
        let mut inc = RowModel::default();
        let mut patched = 0;
        for step in 0..steps {
            push(&mut t, step);
            if update(&mut inc, &t, o, exp) {
                patched += 1;
            }
            let fresh = built(&t, o, exp);
            assert_eq!(
                inc.rows(),
                fresh.rows(),
                "diverged at step {step} (dropped {})",
                t.dropped()
            );
            assert_eq!(inc.drift(&t, o), Drift::None);
        }
        patched
    }

    #[test]
    fn a_group_straddling_the_drop_point_is_patched() {
        let o = opts(TranscriptDensity::Modern);
        let patched = check_capped(20, 200, &o, &no_expansions(), |t, step| {
            // groups of 1-6 alternating authors, one message a step
            let nick = if (step / 6) % 2 == 0 { "alice" } else { "bob" };
            t.chat(step as i64, nick, "hi");
        });
        assert!(patched > 150, "only {patched} drops patched in place");
    }

    #[test]
    fn one_author_flooding_at_the_cap_is_patched() {
        // longer than any group, so splits are what the patch meets
        let o = opts(TranscriptDensity::Modern);
        let patched = check_capped(150, 600, &o, &no_expansions(), |t, step| {
            t.chat(step as i64, "flood", "x");
            if step % 9 == 0 {
                // several drops at once now and then
                t.chat(step as i64, "flood", "y");
                t.chat(step as i64, "flood", "z");
            }
        });
        assert!(patched > 400, "only {patched} drops patched in place");
    }

    #[test]
    fn an_event_run_straddling_the_drop_point_is_patched() {
        let events = |t: &mut Transcript, step: usize| match step % 7 {
            0 | 1 => t.chat(step as i64, "alice", "hi"),
            _ => t.event(step as i64, "someone has joined #test"),
        };
        let o = opts(TranscriptDensity::Modern);
        let collapsed = check_capped(16, 200, &o, &no_expansions(), events);
        // every run expanded, so the front can cut into a run of Flats
        let all: HashSet<u64> = (0..300).collect();
        let expanded = check_capped(16, 200, &o, &all, events);
        assert!(collapsed > 150 && expanded > 150, "{collapsed}, {expanded}");
    }

    #[test]
    fn an_unread_mark_reaching_the_front_is_patched() {
        let mut o = opts(TranscriptDensity::Modern);
        // at cap 20 this is the first message from step 60 until step 61
        o.unread_mark = Some(41);
        check_capped(20, 120, &o, &no_expansions(), |t, step| {
            let nick = if step % 3 == 0 { "bob" } else { "alice" };
            t.chat(step as i64, nick, "hi");
        });
        let events = |t: &mut Transcript, step: usize| t.event(step as i64, "carol has joined");
        check_capped(20, 120, &o, &no_expansions(), events);
    }

    #[test]
    fn a_day_change_at_the_front_is_patched() {
        let o = opts(TranscriptDensity::Modern);
        check_capped(20, 200, &o, &no_expansions(), |t, step| {
            // a new day every 5 messages, mid-group and mid-run
            let at = (step / 5) as i64 * 86_400 + step as i64;
            if step % 4 == 3 {
                t.event(at, "someone has joined #test");
            } else {
                t.chat(at, "alice", "hi");
            }
        });
    }

    #[test]
    fn classic_density_is_patched_at_the_cap() {
        let o = opts(TranscriptDensity::Classic);
        let patched = check_capped(20, 100, &o, &no_expansions(), |t, step| {
            if step % 2 == 0 {
                t.event(step as i64, "someone has joined #test");
            } else {
                t.chat(step as i64, "alice", "hi");
            }
        });
        assert!(patched > 70, "only {patched} drops patched in place");
    }

    /// `append` must produce byte-identical rows to a full `rebuild` at
    /// every step — a divergence would mean the transcript renders
    /// differently depending on whether a message arrived while the tab
    /// was open, a bug easy to miss by eye and obvious once asserted.
    #[test]
    fn incremental_rows_equal_a_full_rebuild_at_every_step() {
        let o = opts(TranscriptDensity::Modern);
        let exp = no_expansions();
        let mut t = Transcript::default();
        let mut inc = RowModel::default();

        let steps = crate::transcript::MAX_TRANSCRIPT_LINES + 50;
        for step in 0..steps {
            // two authors close enough to group, an occasional event run, a
            // day crossing now and then, and every 7th message timestamped
            // slightly before the previous one (bouncer replay interleaving
            // with live traffic)
            let at = (step as i64) * 5 - if step % 7 == 0 { 3 } else { 0 };
            match step % 5 {
                0 => t.chat(at, "alice", "hi"),
                1 => t.chat(at, "alice", "again"),
                2 => t.chat(at, "bob", "hello"),
                3 => t.event(at, "someone has joined #test"),
                _ => t.action(at, "carol", "waves"),
            }
            if step % 4096 == 2048 {
                // a rare, large local-day jump
                t.chat(at + 200_000, "dave", "much later");
            }

            update(&mut inc, &t, &o, &exp);
            let mut fresh = RowModel::default();
            fresh.rebuild(&t, &o, &exp);
            assert_eq!(
                inc.rows(),
                fresh.rows(),
                "diverged at step {step} (transcript len {})",
                t.len()
            );
        }
    }
}
