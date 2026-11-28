//! Rendering a [`Message`] into styled runs.
//!
//! The one place that turns stored structure into something a frontend
//! draws. Not a frontend itself: produces [`StyledRun`]s carrying plain
//! [`Rgb`] colors, which every UI maps to its own type.
//!
//! Protocol/text-level logic lives in the [`irc_proto`] crate; re-exported
//! here so existing call sites keep working.
//!
//! No re-parsing of a line to guess what it was: [`crate::transcript::Message`]
//! already says what it is, who it's from and when, so styling matches on
//! `kind` rather than leading characters (which misrendered a message whose
//! own text began with `***`, `[` or `-`).

pub use irc_proto::casemap::{
    contains_nick, fold_char, fold_rfc1459, fold_rfc1459_strict, fold_str,
};
pub use irc_proto::command::{
    command_matches, split_first_word, split_long_message, split_message_line, translate_slash,
    SlashCommand, SLASH_COMMANDS,
};
pub use irc_proto::ctcp::parse_ctcp;
pub use irc_proto::mirc::{
    clip_chars, clip_mirc_codes, mirc_color, nick_color, parse_mirc_codes, plain_run,
    runs_from_mirc, strip_mirc_codes, BaseColors, MircSeg, StyledRun, NICK_COLORS_DARK,
    NICK_COLORS_LIGHT,
};
pub use irc_proto::modes::{
    apply_mode_delta, mirc_sort_order, mirc_sort_users, mode_takes_param, mode_takes_param_in,
    parse_names, parse_prefix_token, parse_umodes, usermodes_display,
};
pub use irc_proto::numerics::{
    civil_from_days, humanize_numeric, parse_connect_delay_reason, split_list_topic,
    standard_reply, unix_ts_string,
};

use crate::config::TimeDisplay;
use crate::transcript::{Message, MessageKind};
use irc_proto::color::Rgb;

/// Everything that affects how a stored message is drawn but isn't part of
/// the message itself. Timestamp format/timezone live here rather than
/// baked into stored text, so a Settings change re-renders the whole
/// scrollback instead of only new messages.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RenderPrefs {
    pub time_display: TimeDisplay,
    /// Seconds to add to a message's UTC timestamp for the viewer's local
    /// time — see the note on [`format_time`].
    pub utc_offset_secs: i32,
    /// Picks the mIRC and per-nick color palettes.
    pub dark: bool,
}

impl Default for RenderPrefs {
    fn default() -> Self {
        Self {
            time_display: TimeDisplay::Off,
            utc_offset_secs: 0,
            dark: true,
        }
    }
}

/// Format a unix timestamp as a clock time per `display`, or `None` when
/// timestamps are off.
///
/// `offset_secs` shifts UTC to local time rather than consulting a timezone
/// database: the engine has none and shouldn't grow one, and a frontend can
/// always ask its own platform. Wrong only across a DST boundary within one
/// session's scrollback — a smaller error than showing UTC to everyone.
pub fn format_time(at: i64, display: TimeDisplay, offset_secs: i32) -> Option<String> {
    if display == TimeDisplay::Off {
        return None;
    }
    let local = at + offset_secs as i64;
    let tod = local.rem_euclid(86_400);
    let (h, m, s) = (tod / 3600, (tod % 3600) / 60, tod % 60);
    Some(match display {
        TimeDisplay::Seconds => format!("{h:02}:{m:02}:{s:02}"),
        TimeDisplay::Short | TimeDisplay::Off => format!("{h:02}:{m:02}"),
    })
}

/// The `[tag]` amber and NOTICE teal accents — fixed, not part of the theme
/// palette, tuned per-theme only for contrast.
fn tag_color(dark: bool) -> Rgb {
    if dark {
        Rgb::new(210, 170, 90)
    } else {
        Rgb::new(150, 110, 30)
    }
}

fn notice_color(dark: bool) -> Rgb {
    if dark {
        Rgb::new(120, 200, 180)
    } else {
        Rgb::new(30, 120, 100)
    }
}

/// The runs for a message's BODY alone — no nick, no marker, no timestamp.
///
/// What [`style_message`]'s `Chat`/`Action` arms use, pulled out so a
/// grouped transcript's `Head`/`Cont` rows (see `transcript::rows`, which
/// draw the nick separately via [`style_head`]) render text through the
/// identical path. Other kinds fall back to `style_message`'s own
/// "everything else" styling, so callers needn't match on `msg.kind` first.
pub fn style_body(msg: &Message, base: &BaseColors, prefs: &RenderPrefs) -> Vec<StyledRun> {
    match msg.kind {
        MessageKind::Action => runs_from_mirc(&msg.body, base.weak, prefs.dark, true),
        _ => runs_from_mirc(&msg.body, base.default, prefs.dark, false),
    }
}

/// The nick (colored) plus an optional trailing timestamp, for a grouped
/// transcript's author-header row — [`style_body`] renders the same
/// message's text, [`nick_span_for`] with [`NickSlot::Header`] gives the
/// nick's click offsets. Empty for any kind that never becomes a `Head` row
/// (only `Chat`/`Action` do).
pub fn style_head(msg: &Message, base: &BaseColors, prefs: &RenderPrefs) -> Vec<StyledRun> {
    let Some(nick) = msg.source.as_deref() else {
        return Vec::new();
    };
    if !matches!(msg.kind, MessageKind::Chat | MessageKind::Action) {
        return Vec::new();
    }
    let mut out = vec![plain_run(
        nick.to_string(),
        nick_color(nick, prefs.dark),
        false,
    )];
    if let Some(t) = format_time(msg.at, prefs.time_display, prefs.utc_offset_secs) {
        out.push(plain_run(format!("  {t}"), base.weak, false));
    }
    out
}

/// Style one transcript message: `<nick>`/`* nick` markers get a stable
/// per-nick color, `***` events render muted (background status, not
/// chat), `[tag]` lines get an amber tag, notices teal, everything else the
/// default color. mIRC codes in the body are expanded, not shown literally.
pub fn style_message(msg: &Message, base: &BaseColors, prefs: &RenderPrefs) -> Vec<StyledRun> {
    let dark = prefs.dark;
    let mut out: Vec<StyledRun> = Vec::new();
    if let Some(t) = format_time(msg.at, prefs.time_display, prefs.utc_offset_secs) {
        out.push(plain_run(format!("{t} "), base.weak, false));
    }
    match msg.kind {
        MessageKind::Chat => {
            let nick = msg.source.as_deref().unwrap_or("");
            out.push(plain_run(
                format!("<{nick}>"),
                nick_color(nick, dark),
                false,
            ));
            out.push(plain_run(" ", base.default, false));
            out.extend(style_body(msg, base, prefs));
        }
        MessageKind::Action => {
            let nick = msg.source.as_deref().unwrap_or("");
            out.push(plain_run(
                format!("* {nick} "),
                nick_color(nick, dark),
                true,
            ));
            out.extend(style_body(msg, base, prefs));
        }
        MessageKind::Event => {
            // muted gray, not event blue, so events stay background and real messages stand out
            out.push(plain_run("*** ", base.weak, false));
            out.extend(runs_from_mirc(&msg.body, base.weak, dark, false));
        }
        MessageKind::Status => {
            // "[tag] rest" — kind is known, so splitting on the first ']'
            // can't misfire on a message that merely starts with a bracket
            match msg.body.find(']') {
                Some(end) => {
                    out.push(plain_run(&msg.body[..=end], tag_color(dark), false));
                    out.extend(runs_from_mirc(
                        &msg.body[end + 1..],
                        base.default,
                        dark,
                        false,
                    ));
                }
                None => out.extend(runs_from_mirc(&msg.body, base.default, dark, false)),
            }
        }
        MessageKind::Notice => {
            out.extend(runs_from_mirc(&msg.body, notice_color(dark), dark, false))
        }
        MessageKind::Motd | MessageKind::Raw => {
            out.extend(runs_from_mirc(&msg.body, base.default, dark, false))
        }
    }
    out
}

/// Which rendered layout a message's nick offsets are being asked about —
/// see [`nick_span_for`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NickSlot {
    /// [`style_message`]'s inline marker: `12:34 <alice> hello` or
    /// `12:34 * alice waves`. Classic density, or any `Row::Flat` in Modern.
    Inline,
    /// [`style_head`]'s own row: `alice  12:34` — the nick is that job's
    /// first (only colored) run, so its offset is always the start.
    Header,
}

/// The exact nickname span of a rendered message as `(start, length, nick)`
/// in character offsets, for the layout `slot` describes. Timestamp and
/// marker punctuation stay outside the hit target, so a frontend with a
/// monospace transcript can turn those leading characters into a click
/// region without laying the line out as separate widgets. `None` when the
/// message has no clickable nick (only `Chat`/`Action`, and an `Event`
/// whose body leads with a nick, do).
pub fn nick_span_for<'a>(
    msg: &'a Message,
    prefs: &RenderPrefs,
    slot: NickSlot,
) -> Option<(usize, usize, &'a str)> {
    let nick = msg.source.as_deref()?;
    if !matches!(
        msg.kind,
        MessageKind::Chat | MessageKind::Action | MessageKind::Event
    ) {
        return None;
    }
    let nick_len = nick.chars().count();
    match slot {
        NickSlot::Inline => {
            let time_len = format_time(msg.at, prefs.time_display, prefs.utc_offset_secs)
                .map_or(0, |t| t.chars().count() + 1);
            // "<nick>" vs "* nick" vs "*** nick" (an event's body already
            // leads with the nick — see Transcript::push_line_with_nick)
            let marker_before = match msg.kind {
                MessageKind::Chat => 1,
                MessageKind::Event => 4,
                _ => 2,
            };
            Some((time_len + marker_before, nick_len, nick))
        }
        NickSlot::Header => Some((0, nick_len, nick)),
    }
}

/// [`nick_span_for`] with [`NickSlot::Inline`] — the name every existing
/// (Classic-density) call site already uses.
pub fn nick_span<'a>(msg: &'a Message, prefs: &RenderPrefs) -> Option<(usize, usize, &'a str)> {
    nick_span_for(msg, prefs, NickSlot::Inline)
}

/// Character offset, within a message's rendered BODY alone (what
/// [`style_body`] draws), where that body starts once the row prefix
/// (timestamp, `<nick>`/`* nick ` marker, `*** `) is accounted for.
///
/// Mirrors [`style_message`]'s `Chat`/`Action`/`Event` arms exactly: a
/// frontend with a body-relative offset (from [`channel_mentions`]) adds
/// this to place it in the *inline* rendering of the full line. Every other
/// kind's body follows the timestamp directly, so this is 0 for them (a
/// `Status` line's `[tag]` is part of `msg.body` itself, not a marker).
pub fn body_start_chars(msg: &Message, prefs: &RenderPrefs) -> usize {
    let time_len = format_time(msg.at, prefs.time_display, prefs.utc_offset_secs)
        .map_or(0, |t| t.chars().count() + 1);
    let marker_len = match msg.kind {
        // "<nick> " / "* nick " — three characters plus the nick
        MessageKind::Chat | MessageKind::Action => {
            msg.source.as_deref().map_or(0, |n| n.chars().count() + 3)
        }
        MessageKind::Event => 4, // "*** "
        _ => 0,
    };
    time_len + marker_len
}

/// Like [`body_start_chars`], but for a grouped transcript's `Head` row
/// (`build_head_job` in `ui-egui`'s grouped renderer): [`style_head`]'s own
/// text followed by the newline that job inserts before the body. 0 for a
/// message that never becomes a `Head` row.
pub fn head_prefix_chars(msg: &Message, prefs: &RenderPrefs) -> usize {
    if !matches!(msg.kind, MessageKind::Chat | MessageKind::Action) {
        return 0;
    }
    let Some(nick) = msg.source.as_deref() else {
        return 0;
    };
    let mut len = nick.chars().count();
    if let Some(t) = format_time(msg.at, prefs.time_display, prefs.utc_offset_secs) {
        len += 2 + t.chars().count();
    }
    len + 1 // the newline build_head_job inserts before the body
}

/// Channel prefixes [`channel_mentions`] treats as a mention in free-form
/// text. Narrower than the full RFC 2811 set (`#&+!`): `+`/`!` collide too
/// often with ordinary chat (`+1`, `!help`) to auto-detect safely.
const CHANNEL_MENTION_PREFIXES: [char; 2] = ['#', '&'];

/// Punctuation stripped from the front of a scanned word before checking
/// [`CHANNEL_MENTION_PREFIXES`] — lets a mention match wrapped in brackets
/// or quotes, e.g. `[#zombie-warez]`.
const CHANNEL_MENTION_WRAP_LEADING: [char; 5] = ['(', '[', '{', '"', '\''];

/// Punctuation stripped from the end: closing brackets and end-of-sentence
/// punctuation, e.g. `[#zombie-warez]` or `join #general.`
const CHANNEL_MENTION_WRAP_TRAILING: [char; 9] = [')', ']', '}', '"', '\'', '.', ',', '!', '?'];

/// Strip wrap punctuation from `token`, then check what's left starts with
/// a [`CHANNEL_MENTION_PREFIXES`] character and has at least one character
/// after it. Returns `(start_chars, len_chars, name)` relative to `token`.
fn trim_channel_token(token: &str) -> Option<(usize, usize, &str)> {
    let chars: Vec<char> = token.chars().collect();
    let mut start = 0;
    while start < chars.len() && CHANNEL_MENTION_WRAP_LEADING.contains(&chars[start]) {
        start += 1;
    }
    let mut end = chars.len();
    while end > start && CHANNEL_MENTION_WRAP_TRAILING.contains(&chars[end - 1]) {
        end -= 1;
    }
    if end.saturating_sub(start) < 2 || !CHANNEL_MENTION_PREFIXES.contains(&chars[start]) {
        return None;
    }
    let byte_start: usize = chars[..start].iter().map(|c| c.len_utf8()).sum();
    let byte_end: usize = chars[..end].iter().map(|c| c.len_utf8()).sum();
    Some((start, end - start, &token[byte_start..byte_end]))
}

/// Every `#`/`&`-prefixed channel mention in free-form `text`, as
/// `(start_chars, len_chars, name)` — a scan, unlike [`nick_span`], since a
/// mention can appear anywhere rather than at a fixed offset.
///
/// `text` is scanned after [`strip_mirc_codes`], not verbatim: a bot-set
/// topic often wraps its channel plug in color codes
/// (`\x0304#zombie-warez\x03`), invisible in the rendered transcript.
/// Scanning raw would miss the mention (a control byte isn't `#`/`&`) or
/// return an offset the galley never lays out. Stripping first keeps the
/// offsets in the rendered run's coordinate space and `name` free of
/// control bytes before it reaches `IrcApp::join_channel`.
///
/// `name` includes the leading prefix character. Bare punctuation (`#`,
/// `[#]`) and a prefix stuck mid-word (`some#thing`) are skipped.
pub fn channel_mentions(text: &str) -> Vec<(usize, usize, String)> {
    let visible = strip_mirc_codes(text);
    let mut spans = Vec::new();
    let mut chars = visible.char_indices().peekable();
    let mut char_i = 0usize;
    while let Some(&(_, c)) = chars.peek() {
        if c.is_whitespace() || c == ',' {
            chars.next();
            char_i += 1;
            continue;
        }
        let start_char = char_i;
        let (start_byte, _) = *chars.peek().unwrap();
        let mut end_byte = visible.len();
        let mut token_chars = 0usize;
        while let Some(&(b, c)) = chars.peek() {
            if c.is_whitespace() || c == ',' {
                end_byte = b;
                break;
            }
            chars.next();
            token_chars += 1;
        }
        char_i += token_chars;
        let token = &visible[start_byte..end_byte];
        if let Some((rel_start, rel_len, name)) = trim_channel_token(token) {
            spans.push((start_char + rel_start, rel_len, name.to_string()));
        }
    }
    spans
}

/// Case-insensitive `contains` that allocates nothing on the ASCII path.
/// `needle` must already be lowercased by the caller.
///
/// The allocating form ran once per searchable field per pack, so filtering
/// a large catalogue allocated four strings per row per keystroke.
/// Filenames/bots/channels are overwhelmingly ASCII; anything else falls
/// back to the Unicode-correct path.
pub fn contains_fold(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    if !haystack.is_ascii() || !needle.is_ascii() {
        return haystack.to_lowercase().contains(needle);
    }
    let (h, n) = (haystack.as_bytes(), needle.as_bytes());
    n.len() <= h.len() && h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transcript::Transcript;

    fn base() -> BaseColors {
        BaseColors {
            default: Rgb::new(220, 220, 220),
            weak: Rgb::new(120, 120, 120),
        }
    }

    fn prefs(time: TimeDisplay, offset: i32) -> RenderPrefs {
        RenderPrefs {
            time_display: time,
            utc_offset_secs: offset,
            dark: true,
        }
    }

    /// The concatenated text of every run — what the user actually sees.
    fn shown(runs: &[StyledRun]) -> String {
        runs.iter().map(|r| r.text.as_str()).collect()
    }

    #[test]
    fn chat_renders_nick_marker_then_body() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "hello");
        let runs = style_message(t.last().unwrap(), &base(), &prefs(TimeDisplay::Off, 0));
        assert_eq!(shown(&runs), "<alice> hello");
        assert_eq!(runs[0].color, nick_color("alice", true));
        assert_ne!(runs[0].color, base().default);
    }

    #[test]
    fn a_message_whose_text_looks_like_a_marker_renders_as_chat() {
        for body in [
            "*** faking an event",
            "[error] faking a tag",
            "-faking a notice-",
        ] {
            let mut t = Transcript::default();
            t.chat(0, "alice", body);
            let runs = style_message(t.last().unwrap(), &base(), &prefs(TimeDisplay::Off, 0));
            assert_eq!(shown(&runs), format!("<alice> {body}"));
            assert_eq!(
                runs[0].color,
                nick_color("alice", true),
                "{body} should still start with a colored nick"
            );
        }
    }

    #[test]
    fn events_are_muted_and_keep_their_marker() {
        let mut t = Transcript::default();
        t.push_line("*** alice has joined #test".into());
        let b = base();
        let runs = style_message(t.last().unwrap(), &b, &prefs(TimeDisplay::Off, 0));
        assert_eq!(shown(&runs), "*** alice has joined #test");
        assert!(runs.iter().all(|r| r.color == b.weak));
    }

    #[test]
    fn a_status_tag_is_accented_and_its_body_is_not() {
        let mut t = Transcript::default();
        t.push_line("[error] nope".into());
        let b = base();
        let runs = style_message(t.last().unwrap(), &b, &prefs(TimeDisplay::Off, 0));
        assert_eq!(shown(&runs), "[error] nope");
        assert_eq!(runs[0].text, "[error]");
        assert_eq!(runs[0].color, tag_color(true));
        assert_eq!(runs[1].color, b.default);
    }

    #[test]
    fn actions_are_italic_throughout() {
        let mut t = Transcript::default();
        t.action(0, "alice", "waves");
        let runs = style_message(t.last().unwrap(), &base(), &prefs(TimeDisplay::Off, 0));
        assert_eq!(shown(&runs), "* alice waves");
        assert!(runs.iter().all(|r| r.italic));
    }

    #[test]
    fn the_timestamp_is_rendered_not_stored() {
        let mut t = Transcript::default();
        t.chat(1_788_093_296, "alice", "hi"); // 2026-08-30T12:34:56Z
        let m = t.last().unwrap();
        assert_eq!(&*m.body, "hi");

        let off = style_message(m, &base(), &prefs(TimeDisplay::Off, 0));
        assert_eq!(shown(&off), "<alice> hi");
        let short = style_message(m, &base(), &prefs(TimeDisplay::Short, 0));
        assert_eq!(shown(&short), "12:34 <alice> hi");
        let secs = style_message(m, &base(), &prefs(TimeDisplay::Seconds, 0));
        assert_eq!(shown(&secs), "12:34:56 <alice> hi");
    }

    #[test]
    fn timestamps_are_shown_in_local_time() {
        let mut t = Transcript::default();
        t.chat(1_788_093_296, "alice", "hi"); // 12:34:56 UTC
        let m = t.last().unwrap();
        let runs = style_message(m, &base(), &prefs(TimeDisplay::Short, 2 * 3600));
        assert_eq!(shown(&runs), "14:34 <alice> hi");
        // UTC-5, crossing back over midnight is handled by rem_euclid
        let runs = style_message(m, &base(), &prefs(TimeDisplay::Short, -13 * 3600));
        assert_eq!(shown(&runs), "23:34 <alice> hi");
    }

    #[test]
    fn format_time_wraps_correctly_across_the_day_boundary() {
        // 1970-01-01T00:30:00Z at UTC-1 is 23:30 the previous day
        assert_eq!(
            format_time(1800, TimeDisplay::Short, -3600).as_deref(),
            Some("23:30")
        );
        assert!(format_time(0, TimeDisplay::Off, 0).is_none());
    }

    #[test]
    fn nick_span_covers_exactly_the_rendered_nickname() {
        let mut t = Transcript::default();
        t.chat(1_788_093_296, "alice", "hi");
        let m = t.last().unwrap();

        let p = prefs(TimeDisplay::Off, 0);
        let (start, len, nick) = nick_span(m, &p).unwrap();
        assert_eq!(nick, "alice");
        assert_eq!((start, len), (1, 5));
        assert_eq!(
            &shown(&style_message(m, &base(), &p))[start..start + len],
            "alice"
        );

        let p = prefs(TimeDisplay::Short, 0);
        let (start, len, _) = nick_span(m, &p).unwrap();
        assert_eq!(
            &shown(&style_message(m, &base(), &p))[start..start + len],
            "alice"
        );
    }

    #[test]
    fn nick_span_is_none_where_there_is_no_nick_to_click() {
        let mut t = Transcript::default();
        t.push_line("*** something happened".into());
        assert!(nick_span(t.last().unwrap(), &prefs(TimeDisplay::Short, 0)).is_none());
    }

    #[test]
    fn nick_span_covers_the_actor_in_a_join_event() {
        let mut t = Transcript::default();
        t.push_line_with_nick("alice", "*** alice joined".into());
        let m = t.last().unwrap();

        let p = prefs(TimeDisplay::Off, 0);
        let (start, len, nick) = nick_span(m, &p).unwrap();
        assert_eq!(nick, "alice");
        assert_eq!((start, len), (4, 5), "\"*** \" is 4 characters");
        assert_eq!(
            &shown(&style_message(m, &base(), &p))[start..start + len],
            "alice"
        );
    }

    #[test]
    fn style_head_and_style_body_together_cover_style_messages_own_text() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "hello");
        let m = t.last().unwrap();
        let p = prefs(TimeDisplay::Off, 0);
        let head = shown(&style_head(m, &base(), &p));
        let body = shown(&style_body(m, &base(), &p));
        assert_eq!(head, "alice");
        assert_eq!(body, "hello");
        assert_eq!(shown(&style_message(m, &base(), &p)), "<alice> hello");
    }

    #[test]
    fn style_head_appends_the_timestamp_after_the_nick() {
        let mut t = Transcript::default();
        t.chat(1_788_093_296, "alice", "hi"); // 12:34:56 UTC
        let m = t.last().unwrap();
        let head = shown(&style_head(m, &base(), &prefs(TimeDisplay::Short, 0)));
        assert_eq!(head, "alice  12:34");
    }

    #[test]
    fn style_head_is_empty_for_a_kind_that_never_becomes_a_header_row() {
        let mut t = Transcript::default();
        t.push_line("*** alice has joined #test".into());
        let m = t.last().unwrap();
        assert!(style_head(m, &base(), &prefs(TimeDisplay::Off, 0)).is_empty());
    }

    #[test]
    fn nick_span_for_header_starts_at_zero() {
        let mut t = Transcript::default();
        t.chat(0, "alice", "hi");
        let m = t.last().unwrap();
        let (start, len, nick) =
            nick_span_for(m, &prefs(TimeDisplay::Off, 0), NickSlot::Header).unwrap();
        assert_eq!((start, len, nick), (0, 5, "alice"));
        assert_eq!(
            &shown(&style_head(m, &base(), &prefs(TimeDisplay::Off, 0)))[start..start + len],
            "alice"
        );
    }

    #[test]
    fn nick_span_counts_characters_not_bytes() {
        let mut t = Transcript::default();
        t.chat(0, "bjö", "hi");
        let (start, len, _) = nick_span(t.last().unwrap(), &prefs(TimeDisplay::Off, 0)).unwrap();
        assert_eq!((start, len), (1, 3), "bjö is three characters");
    }

    #[test]
    fn a_bare_channel_mention_is_found() {
        let spans = channel_mentions("you must idle in #zw-chat now");
        assert_eq!(spans, vec![(17, 8, "#zw-chat".to_string())]);
    }

    #[test]
    fn a_bracketed_mention_is_unwrapped() {
        let spans = channel_mentions("[#ZOMBIE-WAREZ] warning");
        assert_eq!(spans, vec![(1, 13, "#ZOMBIE-WAREZ".to_string())]);
    }

    #[test]
    fn trailing_sentence_punctuation_is_stripped() {
        let spans = channel_mentions("join #general.");
        assert_eq!(spans, vec![(5, 8, "#general".to_string())]);
    }

    #[test]
    fn comma_separated_mentions_are_both_found() {
        let spans = channel_mentions("#foo,#bar");
        assert_eq!(
            spans,
            vec![(0, 4, "#foo".to_string()), (5, 4, "#bar".to_string())]
        );
    }

    #[test]
    fn a_mention_wrapped_in_mirc_color_codes_is_still_found() {
        let spans = channel_mentions("Join \x0304#ELiTEWAREZ\x03 now");
        assert_eq!(spans, vec![(5, 11, "#ELiTEWAREZ".to_string())]);
    }

    #[test]
    fn a_mention_offset_lands_on_the_rendered_text_not_the_raw_body() {
        let text = "\x02\x0304Join #general\x03\x02 please";
        let spans = channel_mentions(text);
        let visible = strip_mirc_codes(text);
        let (start, len, name) = &spans[0];
        let rendered: String = visible.chars().skip(*start).take(*len).collect();
        assert_eq!(&rendered, name);
    }

    #[test]
    fn a_lone_prefix_character_does_not_count() {
        assert!(channel_mentions("just a # here").is_empty());
        assert!(channel_mentions("[#]").is_empty());
    }

    #[test]
    fn prefixes_prone_to_false_positives_are_not_linkified() {
        assert!(channel_mentions("+1 !help").is_empty());
    }

    #[test]
    fn a_prefix_stuck_mid_word_does_not_count() {
        assert!(channel_mentions("some#thing").is_empty());
    }

    #[test]
    fn body_start_chars_skips_the_inline_marker() {
        let p = prefs(TimeDisplay::Off, 0);
        let mut t = Transcript::default();
        t.chat(0, "alice", "join #general");
        let m = t.last().unwrap();
        let start = body_start_chars(m, &p);
        assert_eq!(
            &shown(&style_message(m, &base(), &p))[start..],
            "join #general"
        );

        let mut t = Transcript::default();
        t.push_line("*** alice has joined #test".into());
        let m = t.last().unwrap();
        assert_eq!(
            &shown(&style_message(m, &base(), &p))[body_start_chars(m, &p)..],
            "alice has joined #test"
        );
    }

    #[test]
    fn head_prefix_chars_skips_the_header_row_and_its_newline() {
        let p = prefs(TimeDisplay::Off, 0);
        let mut t = Transcript::default();
        t.chat(0, "alice", "join #general");
        let m = t.last().unwrap();
        let head = shown(&style_head(m, &base(), &p));
        let joined = format!("{head}\n{}", shown(&style_body(m, &base(), &p)));
        assert_eq!(&joined[head_prefix_chars(m, &p)..], "join #general");
    }
}
