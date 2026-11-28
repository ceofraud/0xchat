//! Shared data types for 0xchat: channels, users, WHOIS/WHO blocks, the
//! `Tab` identity enum and the `Global` borrow bundle passed to session
//! methods. Pure data — no connection or UI logic.

use std::collections::HashMap;

use crate::config::{MotdDisplay, TimeDisplay};
use crate::format::contains_fold;
use crate::ids::{ChannelId, DccChatId, DmId, SessionId};
// owned by crate::transcript; re-exported so crate::model:: paths keep working
pub use crate::transcript::{MessageKind, ReadCursor, Transcript, MAX_TRANSCRIPT_LINES};

// protocol concepts, not app state; live in irc_proto::modes, re-exported
// so crate::model:: call sites keep working
pub use irc_proto::modes::{
    mode_for_prefix_in, prefix_for_mode_in, ChannelUser, DEFAULT_PREFIX_MODES,
};

/// A single IRC channel: its transcript, the list of users currently in it
/// (from JOIN/PART/QUIT/NICK/KICK and the RFC 2812 §3.2.5 `353` NAMES
/// reply), and its topic (RFC 2812 §3.2.4).
#[derive(Clone)]
pub struct Channel {
    /// Stable identity — see [`crate::ids`]. Never reused, so a
    /// `Tab::Channel` latched onto this channel either still resolves here
    /// or resolves to nothing, never a different channel that slid into
    /// the same position after this one closed.
    pub id: ChannelId,
    pub name: String,
    pub users: crate::members::Members,
    pub transcript: Transcript,
    /// Background text activity shown in the sidebar. Server events stay
    /// in the transcript/read cursor but don't become chat badges.
    pub activity: ConversationActivity,
    /// Empty means none set (RPL_NOTOPIC / 331).
    pub topic: String,
    /// From `324` RPL_CHANNELMODEIS (e.g. `+nt`, may include arguments
    /// like a key), kept in sync with later MODE changes.
    pub modes: String,
    /// From `329` RPL_CREATIONTIME.
    pub created: Option<i64>,
    /// From `367` RPL_BANLIST.
    pub bans: Vec<MaskEntry>,
    /// From `346` RPL_INVITELIST.
    pub invite_masks: Vec<MaskEntry>,
    /// From `348` RPL_EXCEPTLIST.
    pub exceptions: Vec<MaskEntry>,
    /// Per [`MaskListKind`], whether a listing of it is being received (an
    /// entry arrived, its end-of-list hasn't). The first entry of a new
    /// listing replaces the old list rather than appending to it.
    pub mask_lists_receiving: [bool; 3],
    /// Bumped on every `users` change. Lets the UI cache the mIRC-sorted
    /// display order instead of re-sorting every frame.
    pub users_generation: u64,
    /// The mIRC-sorted display order as *indices into `users`*, valid when
    /// `sorted_users_gen` matches `users_generation`.
    ///
    /// Indices rather than cloned [`ChannelUser`]s: a clone duplicated
    /// every member's nick and mode vector each time the cache rebuilt —
    /// the single biggest allocation in a frame on a large channel.
    pub sorted_users_cache: Vec<u32>,
    pub sorted_users_gen: u64,
    /// Our own status modes here, cached against `users_generation`.
    ///
    /// Finding them means scanning the member list for our own nick, which
    /// the moderation menu needs every frame — O(members) otherwise. A
    /// nick change updates the member entry and bumps the generation.
    pub own_modes_cache: Vec<char>,
    pub own_modes_gen: u64,
    /// `transcript.total_ever()` when this channel was last captured into
    /// durable history.
    ///
    /// On the channel, not an app-level `HashMap` keyed by server+channel:
    /// the per-frame staleness check is the whole point, and building that
    /// map key cost a case-folded name plus a formatted string per
    /// channel, per frame, whether or not anything changed. Here the check
    /// is an integer compare, and it can't outlive the channel it
    /// describes (the map was never pruned).
    pub history_revision: u64,
}

/// One mask from a channel mask-list reply (`367` ban, `346` invite,
/// `348` exception): the mask plus who set it and when (when sent).
#[derive(Clone, Debug, PartialEq)]
pub struct MaskEntry {
    pub mask: String,
    pub setter: String,
    pub time: Option<i64>,
}

/// Which channel mask list a reply belongs to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MaskListKind {
    Ban,
    Invite,
    Exception,
}

impl Channel {
    /// Record one mask-list entry: the first of a new listing replaces
    /// whatever an earlier listing left, so asking twice doesn't show every
    /// entry twice (or keep masks since removed).
    pub fn receive_mask(&mut self, kind: MaskListKind, entry: MaskEntry) {
        let receiving = &mut self.mask_lists_receiving[kind as usize];
        let fresh = !*receiving;
        *receiving = true;
        let list = self.mask_list_mut(kind);
        if fresh {
            list.clear();
        }
        list.push(entry);
    }

    /// The end-of-list numeric for `kind` arrived.
    pub fn end_mask_list(&mut self, kind: MaskListKind) {
        if !self.mask_lists_receiving[kind as usize] {
            // an empty listing: nothing is set any more
            self.mask_list_mut(kind).clear();
        }
        self.mask_lists_receiving[kind as usize] = false;
    }

    pub fn mask_list_mut(&mut self, kind: MaskListKind) -> &mut Vec<MaskEntry> {
        match kind {
            MaskListKind::Ban => &mut self.bans,
            MaskListKind::Invite => &mut self.invite_masks,
            MaskListKind::Exception => &mut self.exceptions,
        }
    }

    pub fn push_line(&mut self, line: String) {
        self.transcript.push_line(line);
    }

    /// Event line whose leading nick should be clickable; see
    /// [`Transcript::push_line_with_nick`].
    pub fn push_line_with_nick(&mut self, nick: &str, line: String) {
        self.transcript.push_line_with_nick(nick, line);
    }
}

/// A private (1:1) conversation with a nick: its transcript only.
#[derive(Clone)]
pub struct DmChannel {
    pub id: DmId,
    pub nick: String,
    pub transcript: Transcript,
    pub activity: ConversationActivity,
}

/// The small activity indicator for a conversation tab, ordered by weight.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum ConversationActivity {
    #[default]
    None,
    Message,
    Mention,
}

impl ConversationActivity {
    pub fn promote_message(&mut self) {
        if *self == Self::None {
            *self = Self::Message;
        }
    }

    pub fn promote_mention(&mut self) {
        *self = Self::Mention;
    }
}

impl DmChannel {
    pub fn push_line(&mut self, line: String) {
        self.transcript.push_line(line);
    }
}

/// One channel from the RFC 2812 §3.2.6 `LIST` reply (`322` RPL_LIST):
/// name, visible user count, channel modes (some ircds prepend them to the
/// topic as `[+nt] …` — see `split_list_topic`), and topic.
#[derive(Clone, Debug, PartialEq)]
pub struct ListEntry {
    pub name: String,
    pub users: usize,
    /// Empty when the server's topic carried no mode block.
    pub modes: String,
    pub topic: String,
}

/// Compute the filtered + sorted view over `entries` for the channel
/// browser: indices into `entries`, in display order.
///
/// The twin of [`crate::xdcc::compute_view`]: returns *indices* so a
/// frontend renders straight out of `channel_list` instead of deep-cloning
/// every matching `ListEntry`, and is a free function over a slice so it's
/// unit-testable without a live session (a `/list` on a large network can
/// be tens of thousands of channels).
pub fn compute_list_view(
    entries: &[ListEntry],
    filter: &str,
    sort: ListSort,
    asc: bool,
) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    let mut view: Vec<usize> = entries
        .iter()
        .enumerate()
        .filter(|(_, e)| {
            filter.is_empty()
                || contains_fold(&e.name, &filter)
                || contains_fold(&e.modes, &filter)
                || contains_fold(&e.topic, &filter)
        })
        .map(|(i, _)| i)
        .collect();
    match sort {
        ListSort::Name => view.sort_by(|&a, &b| cmp_fold(&entries[a].name, &entries[b].name)),
        ListSort::Users => view.sort_by_key(|&i| entries[i].users),
        ListSort::Topic => view.sort_by(|&a, &b| cmp_fold(&entries[a].topic, &entries[b].topic)),
    }
    if !asc {
        view.reverse();
    }
    view
}

/// `a.to_lowercase().cmp(&b.to_lowercase())`, without lowercasing either
/// into a new string: a sort of tens of thousands of names used to
/// allocate a key for each. The one exception is a capital sigma, whose
/// lowercase depends on whether it ends a word, which only
/// `str::to_lowercase` knows.
fn cmp_fold(a: &str, b: &str) -> std::cmp::Ordering {
    if a.is_ascii() && b.is_ascii() {
        let a = a.bytes().map(|c| c.to_ascii_lowercase());
        return a.cmp(b.bytes().map(|c| c.to_ascii_lowercase()));
    }
    if a.contains('Σ') || b.contains('Σ') {
        return a.to_lowercase().cmp(&b.to_lowercase());
    }
    // chars compare in the same order as their UTF-8 encodings
    let a = a.chars().flat_map(char::to_lowercase);
    a.cmp(b.chars().flat_map(char::to_lowercase))
}

/// Apply a click on a sort-column header: clicking the active column flips
/// direction, clicking a new one selects it with `default_asc`. Shared by
/// the channel browser and the XDCC browser, which had grown identical
/// copies of this.
pub fn toggle_sort<T: PartialEq>(current: &mut T, asc: &mut bool, clicked: T, default_asc: bool) {
    if *current == clicked {
        *asc = !*asc;
    } else {
        *current = clicked;
        *asc = default_asc;
    }
}

/// Move a wrapping selection index by one step — Up from the first row
/// lands on the last, Down from the last lands on the first. Shared by
/// every "arrow key cycles a highlighted row" popup (`IrcApp::move_command_selection`,
/// the command palette) so they agree on the same wrap behavior. Returns 0
/// for an empty list.
pub fn wrapping_step(index: usize, len: usize, back: bool) -> usize {
    if len == 0 {
        return 0;
    }
    if back {
        (index + len - 1) % len
    } else {
        (index + 1) % len
    }
}

/// A received INVITE (RFC 2812 §3.2.7): who invited us to which channel.
#[derive(Clone, Debug, PartialEq)]
pub struct Invite {
    pub from: String,
    pub channel: String,
}

/// Accumulated WHOIS info (RFC 2812 §3.4.1, replies `311/312/313/317/318/319`
/// and `301` RPL_AWAY).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WhoisInfo {
    pub nick: String,
    pub user: String,
    pub host: String,
    pub realname: String,
    pub server: String,
    pub server_info: String,
    pub channels: String,
    pub idle_secs: Option<u64>,
    pub away: Option<String>,
    pub operator: bool,
}

/// One row from a WHO reply (RFC 2812 §3.4.2, `352` RPL_WHOREPLY).
#[derive(Clone, Debug, PartialEq)]
pub struct WhoEntry {
    pub channel: String,
    pub user: String,
    pub host: String,
    pub server: String,
    pub nick: String,
    pub flags: String,
    pub realname: String,
}

/// Sort key for the channel browser.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ListSort {
    Name,
    Users,
    Topic,
}

/// App-wide state a session may touch while processing events: the active
/// tab, the remembered-channels map, app-level display preferences and the
/// DCC manager. Split-borrowed out of `IrcApp` so a session method can
/// mutate both its own state and these globals together.
pub struct Global<'a> {
    pub active: &'a mut Tab,
    pub remembered_channels: &'a mut HashMap<String, Vec<String>>,
    pub show_pings: bool,
    pub motd_display: MotdDisplay,
    pub time_display: TimeDisplay,
    /// App-wide because sessions can be removed and recreated while their
    /// history remains useful.
    pub channel_history: &'a mut crate::channel_history::ChannelHistoryStore,
    pub save_channel_history: bool,
    pub channel_history_lines: usize,
    pub attention_pending: &'a mut bool,
    /// Set when a session changes something that belongs in `config.json`
    /// (currently the remembered-channel list); the frontend-agnostic tick
    /// turns this into one debounced write instead of a write per event.
    pub settings_dirty: &'a mut bool,
    pub dcc: &'a mut crate::dcc::DccManager,
    /// Every joined channel's `PRIVMSG` traffic is offered to this; it
    /// recognises pack announcements itself and ignores the rest (see
    /// `crate::xdcc::PackStore::observe`).
    pub xdcc: &'a mut crate::xdcc::PackStore,
}

#[derive(Debug, PartialEq, Eq, Hash, Clone, Copy, Default)]
pub enum Tab {
    /// No window selected: the empty central-panel state. The Servers tab
    /// this used to mean is now the Networks dialog (modal, not a tab) —
    /// this variant survives as `close_tab`'s fallback.
    #[default]
    Connect,
    Server(SessionId),
    ChannelList(SessionId),
    /// `MotdDisplay::Tab` mode.
    Motd(SessionId),
    Channel(SessionId, ChannelId),
    Private(SessionId, DmId),
    /// App-level, not tied to one session.
    Dcc,
    /// App-level: the direct connection survives IRC disconnects.
    DccChat(DccChatId),
    /// App-level, not tied to one session.
    XdccBrowser,
}

/// The id of the session a tab belongs to (`None` for the Servers tab and
/// the app-level DCC tabs).
pub fn tab_session(tab: &Tab) -> Option<SessionId> {
    match tab {
        Tab::Server(s)
        | Tab::ChannelList(s)
        | Tab::Motd(s)
        | Tab::Channel(s, _)
        | Tab::Private(s, _) => Some(*s),
        Tab::Connect | Tab::Dcc | Tab::DccChat(_) | Tab::XdccBrowser => None,
    }
}

/// Whether `tab` is an app-level destination that owns the whole content
/// area on its own: Transfers and the XDCC Browser aggregate every network
/// at once, so no single network is "the" one beside them — the Modern
/// nav shell hides its channel column for these rather than leaving an
/// arbitrary network's channels selected.
///
/// `Tab::DccChat` is deliberately *not* app-level: even though the
/// connection outlives its IRC session, the chat is still listed under
/// that session's DIRECT group, so the column stays up.
pub fn tab_is_app_level(tab: &Tab) -> bool {
    matches!(tab, Tab::Dcc | Tab::XdccBrowser)
}

#[cfg(test)]
mod list_view_tests {
    use super::*;

    fn entry(name: &str, users: usize, modes: &str, topic: &str) -> ListEntry {
        ListEntry {
            name: name.into(),
            users,
            modes: modes.into(),
            topic: topic.into(),
        }
    }

    fn sample() -> Vec<ListEntry> {
        vec![
            entry("#rust", 900, "+nt", "Systems programming"),
            entry("#Zebra", 12, "+m", "stripes"),
            entry("#apple", 300, "", "Fruit and COMPUTERS"),
        ]
    }

    #[test]
    fn sorts_by_name_ignoring_case() {
        let e = sample();
        let view = compute_list_view(&e, "", ListSort::Name, true);
        let names: Vec<&str> = view.iter().map(|&i| e[i].name.as_str()).collect();
        assert_eq!(names, ["#apple", "#rust", "#Zebra"]);
    }

    /// The comparison no longer builds lowercase keys; the order must be
    /// exactly the one `to_lowercase` keys gave, ties kept in list order.
    #[test]
    fn name_and_topic_order_matches_lowercased_keys() {
        let names = [
            "#Rust",
            "#rust",
            "#RUST-de",
            "#apple",
            "#Äpfel",
            "#äpfel",
            "#Zebra",
            "#zeb",
            "#ΣΟΦΙΑ",
            "#σοφια",
            "#Σ",
            "#straße",
            "#STRASSE",
            "#İstanbul",
            "#istanbul",
            "#日本",
            "#",
            "",
            "#a",
            "#A",
            "#[x]",
            "#_x",
            "#ǅ",
        ];
        let e: Vec<ListEntry> = names
            .iter()
            .enumerate()
            .map(|(i, n)| entry(n, i, "", &format!("{} topic", n.to_uppercase())))
            .collect();
        for sort in [ListSort::Name, ListSort::Topic] {
            let key = |i: usize| match sort {
                ListSort::Topic => e[i].topic.to_lowercase(),
                _ => e[i].name.to_lowercase(),
            };
            let mut expected: Vec<usize> = (0..e.len()).collect();
            expected.sort_by_cached_key(|&i| key(i));
            assert_eq!(compute_list_view(&e, "", sort, true), expected, "{sort:?}");
        }
    }

    #[test]
    fn descending_reverses() {
        let e = sample();
        let view = compute_list_view(&e, "", ListSort::Users, false);
        let users: Vec<usize> = view.iter().map(|&i| e[i].users).collect();
        assert_eq!(users, [900, 300, 12]);
    }

    #[test]
    fn filters_across_name_modes_and_topic() {
        let e = sample();
        let by_name = compute_list_view(&e, "ZEB", ListSort::Name, true);
        assert_eq!(by_name.len(), 1);
        assert_eq!(e[by_name[0]].name, "#Zebra");

        let by_topic = compute_list_view(&e, "computers", ListSort::Name, true);
        assert_eq!(by_topic.len(), 1);
        assert_eq!(e[by_topic[0]].name, "#apple");

        let by_modes = compute_list_view(&e, "+m", ListSort::Name, true);
        assert_eq!(by_modes.len(), 1);
        assert_eq!(e[by_modes[0]].name, "#Zebra");

        assert!(compute_list_view(&e, "nothing here", ListSort::Name, true).is_empty());
    }

    #[test]
    fn an_empty_filter_keeps_every_row() {
        let e = sample();
        assert_eq!(compute_list_view(&e, "   ", ListSort::Name, true).len(), 3);
        assert_eq!(compute_list_view(&e, "", ListSort::Name, true).len(), 3);
    }

    #[test]
    fn an_empty_list_yields_an_empty_view() {
        assert!(compute_list_view(&[], "x", ListSort::Name, true).is_empty());
    }

    #[test]
    fn toggle_sort_flips_only_the_active_column() {
        let (mut sort, mut asc) = (ListSort::Users, false);

        toggle_sort(&mut sort, &mut asc, ListSort::Users, false);
        assert_eq!((sort, asc), (ListSort::Users, true), "same column flips");

        toggle_sort(&mut sort, &mut asc, ListSort::Name, true);
        assert_eq!(
            (sort, asc),
            (ListSort::Name, true),
            "a new column takes its default direction"
        );

        toggle_sort(&mut sort, &mut asc, ListSort::Name, true);
        assert_eq!((sort, asc), (ListSort::Name, false), "and then flips");
    }

    #[test]
    fn wrapping_step_wraps_at_both_ends() {
        assert_eq!(
            wrapping_step(0, 3, true),
            2,
            "back from the first wraps to the last"
        );
        assert_eq!(
            wrapping_step(2, 3, false),
            0,
            "forward from the last wraps to the first"
        );
        assert_eq!(
            wrapping_step(1, 3, false),
            2,
            "otherwise just steps forward"
        );
        assert_eq!(wrapping_step(1, 3, true), 0, "otherwise just steps back");
    }

    #[test]
    fn wrapping_step_on_an_empty_list_is_always_zero() {
        assert_eq!(wrapping_step(0, 0, true), 0);
        assert_eq!(wrapping_step(0, 0, false), 0);
    }
}

#[cfg(test)]
mod tab_tests {
    use super::*;

    #[test]
    fn app_level_tabs_are_exactly_the_ones_without_a_network() {
        let s = SessionId::new(0);
        for tab in [
            Tab::Server(s),
            Tab::ChannelList(s),
            Tab::Motd(s),
            Tab::Channel(s, ChannelId::new(0)),
            Tab::Private(s, DmId::new(0)),
            Tab::Connect,
            Tab::DccChat(DccChatId::new(0)),
        ] {
            assert!(
                !tab_is_app_level(&tab),
                "{tab:?} still belongs to a network"
            );
        }
        assert!(tab_is_app_level(&Tab::Dcc));
        assert!(tab_is_app_level(&Tab::XdccBrowser));
    }
}

/// What went wrong in a [`SessionAlert`] — it decides which fix a frontend
/// offers beside the message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlertKind {
    /// The nick was refused (`433`/`432`/`437`): offer picking another.
    NickInUse,
    /// The server refused our credentials (`464`, SASL `904`…) or banned
    /// us (`465`): offer the identity.
    Auth,
    /// The connection failed or the server closed it (`ERROR`): offer a
    /// reconnect.
    Connection,
    /// A channel needs a registered nick (`477`), or NickServ refused the
    /// saved password: offer the NickServ setup assistant.
    NickServ,
}

/// The most recent error on a session worth interrupting the user for —
/// as opposed to the transcript, which records everything. Kept until the
/// user dismisses it or the next connect attempt starts.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SessionAlert {
    pub kind: AlertKind,
    pub text: String,
}

/// How a [`Notice`] should read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoticeKind {
    /// Confirmation that something worked ("Settings saved"); fades on its
    /// own.
    Info,
    /// Something the user asked for couldn't be done; stays until dismissed.
    Error,
}

/// A short app-level message not tied to any session — see
/// [`crate::app::IrcApp::notify`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    /// Unique for the app's lifetime, so a frontend can key fades on it.
    pub id: u64,
    pub kind: NoticeKind,
    pub text: String,
    pub at: std::time::Instant,
}
