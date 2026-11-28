//! The application state, and the operations a frontend drives it with.
//!
//! GUI-framework-agnostic: [`IrcApp`] owns the engine half (saved servers,
//! live [`crate::session::ServerSession`]s, DCC and XDCC) alongside a
//! [`UiState`] describing what should be on screen; a frontend renders that
//! state and calls back in. Per-frame maintenance common to every frontend
//! (draining connection/DCC events, reconnect timers, debounced saves) lives
//! in [`IrcApp::tick`](frame). Toolkit-specific bookkeeping belongs in that
//! frontend's own crate.

pub mod completion;
mod composer;
pub use composer::LineBudget;
pub use servers::XDCC_PRESETS;
pub mod frame;
pub mod helpers;
pub mod history;
mod input;
pub mod modals;
pub mod moderation;
mod nickserv;
pub use nickserv::{NickServAction, NickServSetup, NickServStep};
mod servers;
mod sessions;
mod tabs;
mod transfers;

use std::collections::HashMap;

use crate::channel_history::ChannelHistoryStore;
use crate::config::{MotdDisplay, ServerEntry};
use crate::conn::Identity;
use crate::dcc::{DccManager, DccOfferKind, DccTransferStatus};
use crate::ids::{ChannelId, DccChatId, DccOfferId, DmId, IdGen, SessionId};
use crate::model::{tab_session, Global, Tab};
use crate::session::ServerSession;
use crate::wake::Waker;

/// The application state: saved-server list, flat "active selection"
/// mirror, and one [`ServerSession`] per live (or recently used) connection.
pub struct IrcApp {
    pub(crate) persistence: crate::persistence::Persistence,
    next_event_session: usize,
    // ---- global identity (default for every server that does not override) ----
    /// Default for all servers; a server whose "override" checkbox is set
    /// uses its own instead.
    pub nick: String,
    pub username: String,
    pub realname: String,
    pub password: String,
    /// Global SASL account name; empty means log in as the nick.
    pub account: String,
    /// Whether the user has ever explicitly saved the Identity dialog — see
    /// [`crate::config::Config::identity_configured`]. Drives the first-run
    /// checklist's Identity mark.
    pub identity_configured: bool,
    /// Active selection's hostname.
    pub host: String,
    /// Active selection's port (textual, mid-edit safe).
    pub port: String,
    pub tls: bool,
    pub auto_reconnect: bool,
    /// Pre-session guidance status shown in the status bar; once a session
    /// exists, its own `status` takes over.
    pub status: String,

    // ---- saved servers (server list widget) ----
    /// Mirrored in config.json.
    pub servers: Vec<ServerEntry>,
    /// Index into `servers` of the Networks dropdown selection / menu
    /// Connection item target.
    pub active_server: Option<usize>,
    /// `None` shows the Servers picker view of the Networks dialog,
    /// `Some(_)` shows the Add/Edit Server view.
    pub server_edit: Option<ServerEntry>,
    /// `Some(i)` when editing `servers[i]`, `None` when adding new.
    pub editing_index: Option<usize>,

    // ---- sessions (multi-server) ----
    /// One entry per connection (or recently disconnected server); each
    /// owns its socket, identity, transcript, channels, DMs and reconnect
    /// state.
    pub sessions: Vec<ServerSession>,
    next_session_id: IdGen<SessionId>,

    // ---- remembered channels (rejoin-on-restart dialog) ----
    /// Keyed by `host:port` — live copy of `config.json`'s
    /// `channels_by_server`, updated on every JOIN/PART echo.
    pub remembered_channels: HashMap<String, Vec<String>>,

    // ---- durable channel history ----
    /// Recent structured scrollback restored across launches. Kept outside
    /// `config.json` so message traffic doesn't rewrite connection settings.
    pub channel_history: ChannelHistoryStore,
    pub history_save_due: Option<std::time::Instant>,
    /// Last persistence failure already reported to the user, per file —
    /// both saves run unprompted (settings on every keystroke and exit,
    /// history on a 1s debounce), so an unwritable config dir would
    /// otherwise say nothing or say it constantly; reported once per
    /// distinct message.
    pub settings_dirty: bool,
    pub settings_save_due: Option<std::time::Instant>,
    pub settings_save_error: Option<String>,
    pub history_save_error: Option<String>,
    pub download_history_save_error: Option<String>,
    pub download_history_save_due: Option<std::time::Instant>,
    pub xdcc_save_error: Option<String>,
    pub xdcc_save_due: Option<std::time::Instant>,
    /// When the XDCC catalogue is next checked for packs past Settings >
    /// Files "Remove packs not seen for", and the retention (seconds) the
    /// last check used — a changed setting is applied on the next tick
    /// rather than at the next scheduled check.
    pub xdcc_cleanup_due: Option<std::time::Instant>,
    pub xdcc_cleanup_applied: Option<u64>,
    /// One-shot frontend window-attention request, set by a background
    /// mention and consumed during `tick`.
    pub attention_pending: bool,

    // ---- restore-connections (first-run checklist step 3) ----
    /// Servers (`host:port`) connected when the app last closed, not yet
    /// restored. Drives the "Restore Connections" checklist step; emptied
    /// by [`IrcApp::restore_connections`] as each reconnects.
    pub restore_connections: Vec<String>,
    /// Wakes the GUI (repaint) when a connection thread has a new event.
    pub waker: Waker,

    // ---- DCC (direct client-to-client chat / file transfer) ----
    pub dcc: DccManager,

    // ---- XDCC pack browser ----
    /// Every XDCC pack seen across joined channels — this session's, plus
    /// the saved catalogue when Settings > Files "Save collected packs" is
    /// on.
    pub xdcc: crate::xdcc::PackStore,
    /// Every XDCC pack requested this session, oldest first, capped at
    /// [`MAX_XDCC_REQUESTS`]: what a failed download's "Retry" asks for
    /// again. Copies, not indices into `xdcc.packs`, which evicts and
    /// reorders — and a pack the bot stopped announcing can still be asked
    /// for.
    pub xdcc_requests: Vec<crate::xdcc::Pack>,

    /// Everything the frontend renders and the user manipulates.
    pub ui: UiState,
}

/// The view state of the application: what to display and what the user has
/// chosen, never anything toolkit-specific (that lives in `ui-egui`).
#[derive(Default)]
pub struct UiState {
    // ---- tabs ----
    pub active: Tab,
    /// Where a grouped transcript's "New messages" divider renders: the tab
    /// it was latched for, and that tab's absolute read position
    /// (`Transcript::read_abs`) when it became active.
    ///
    /// Not re-derived from the transcript's `ReadCursor` on demand: the
    /// active tab is marked read every frame, so by render time `unread()`
    /// is already zero — this remembers where reading *started*. Re-latched
    /// only when `active` changes, never every frame.
    pub unread_mark: Option<(Tab, u64)>,
    pub input: String,

    // ---- tab-completion ----
    /// Candidates cycled by Tab / Shift+Tab.
    pub tab_matches: Vec<String>,
    pub tab_index: usize,
    pub tab_prefix: String,

    // ---- slash-command completion ----
    /// Empty = popup closed.
    pub cmd_matches: Vec<&'static crate::format::SlashCommand>,
    pub cmd_index: usize,
    /// The exact input the user pressed Escape on; popup stays shut while
    /// `input` still equals it, reopens once they type again.
    pub cmd_dismissed_at: Option<String>,

    // ---- chat input history (Arrow Up/Down recall) ----
    /// Oldest first. Plain chat text is never recorded here.
    pub input_history: Vec<String>,
    /// `None` means the input box holds the live (not-yet-submitted) draft.
    pub history_index: Option<usize>,
    /// In-progress input saved when browsing starts, restored past the
    /// newest history entry.
    pub history_draft: String,

    // ---- mIRC-style UI ----
    /// The network rail itself is permanent chrome with no flag; this is
    /// the left channel column.
    pub sidebar_open: bool,
    pub show_users: bool,
    /// Resolved against the OS each frame when `System` (see `update`,
    /// which calls `ctx.set_theme` before `theme::apply`).
    pub theme_mode: crate::config::ThemeMode,
    /// Ignored when `theme_mode` is `Darcula` (pins its own) or resolved
    /// theme is light.
    pub dark_theme: crate::config::DarkTheme,
    /// Ignored under `ThemeMode::Darcula`.
    pub accent_mode: crate::config::AccentMode,
    pub transcript_density: crate::config::TranscriptDensity,
    pub nav_style: crate::config::NavStyle,
    pub show_pings: bool,
    pub motd_display: MotdDisplay,
    pub time_display: crate::config::TimeDisplay,
    pub save_channel_history: bool,
    pub channel_history_lines: usize,
    /// Skip the rejoin dialog and JOIN every remembered channel on connect.
    pub auto_rejoin: bool,
    /// `None` means the per-OS default UI font — see `oxchat_egui::fonts`.
    pub ui_font: Option<crate::config::FontChoice>,
    pub ui_font_size: f32,
    /// `None` means the bundled Hack monospace font.
    pub chat_font: Option<crate::config::FontChoice>,
    pub chat_font_size: f32,
    /// Seconds to add to a message's UTC timestamp for the viewer's local
    /// time. No bundled timezone database — the frontend resolves this once
    /// at startup; until then timestamps read as UTC.
    pub utc_offset_secs: i32,
    pub identity_open: bool,
    pub networks_open: bool,
    /// The Networks dialog's Servers picker is showing "Remove '<name>'?" in
    /// place of the normal row, waiting for confirm/cancel. Reset whenever
    /// the picker selection changes or the dialog closes.
    pub confirm_remove_server: bool,
    /// The Servers picker is asking whether to add the XDCC preset
    /// networks, in place of the normal row. Reset like
    /// `confirm_remove_server`.
    pub confirm_xdcc_presets: bool,
    /// The Servers picker's inline Quick Connect panel (lightning-bolt
    /// toggle) is expanded.
    pub quick_connect_open: bool,
    /// Parsed live by [`crate::quick_connect::parse_address`] for its
    /// status badge and Connect button state.
    pub quick_connect_input: String,
    pub prefs_open: bool,
    /// An XDCC pack request held back by the duplicate-download check
    /// (Settings > Files), waiting on the "Download again?" prompt. A copy,
    /// not an index into `xdcc.packs`: the catalogue can evict and reorder
    /// while the prompt is open, and "Yes" must request the pack it named.
    /// `None` when nothing is pending.
    pub pending_redownload: Option<crate::xdcc::Pack>,
    /// An XDCC pack request held back because its channel isn't joined (or
    /// its server isn't connected), waiting on the "Join channel?" prompt —
    /// see `IrcApp::confirm_xdcc_join`. A copy, like `pending_redownload`.
    pub pending_xdcc_join: Option<crate::xdcc::Pack>,
    /// Settings > Files "Save collected packs between sessions".
    pub save_xdcc_packs: bool,
    /// Settings > Files "Remove packs not seen for" `xdcc_cleanup_after`
    /// `xdcc_cleanup_unit`s.
    pub xdcc_cleanup: bool,
    pub xdcc_cleanup_after: u32,
    pub xdcc_cleanup_unit: crate::config::RetentionUnit,
    /// Set when a menu action wants keyboard focus moved to the input bar
    /// (one-shot, cleared by `ui_input_bar`).
    pub focus_input: bool,
    pub show_about: bool,
    pub dcc_open: bool,
    pub xdcc_open: bool,
    /// The NickServ setup assistant, while open.
    pub nickserv_setup: Option<NickServSetup>,
    /// How many times the assistant was opened: tells a frontend that a
    /// reopen (another menu item over an open assistant) needs fresh fields.
    pub nickserv_opened: u64,

    // ---- window geometry persistence ----
    /// Written through to `config.json` (debounced) so a restart reopens
    /// where the user left it. `None` until the first frame reports a real
    /// rect.
    pub window: Option<crate::config::WindowState>,
    /// Deadline (start-of-change + debounce) to save at.
    pub window_save_due: Option<std::time::Instant>,

    // ---- notices ----
    /// App-level messages the frontend shows until they expire or are
    /// dismissed, oldest first — see [`IrcApp::notify`].
    pub notices: Vec<crate::model::Notice>,
    pub next_notice_id: u64,
}

/// How many XDCC requests [`IrcApp::xdcc_requests`] remembers for "Retry".
pub const MAX_XDCC_REQUESTS: usize = 200;

/// How many past slash commands Arrow Up/Down can recall.
pub const MAX_INPUT_HISTORY: usize = 500;

/// One-shot menu-bar actions; handled after menus close so popup closures
/// never hold a borrow of `self` across frames.
#[derive(Debug, Clone, Copy)]
pub enum MenuAction {
    Connect,
    ConnectServer(usize),
    ManageIdentity,
    ManageServers,
    SaveSettings,
    List,
    Dcc,
    XdccBrowser,
    Disconnect,
    About,
    NickServ(NickServAction),
}

/// Right-click (context menu) target on a sidebar row. Carries the same
/// stable ids as [`Tab`] so a right-click and the row it fired from name the
/// same conversation even if something else in the list closed meanwhile.
#[derive(Debug, Clone, Copy)]
pub enum TabContext {
    /// "Close" disconnects + removes the session.
    Server(SessionId),
    /// "Close" parts the channel and closes the tab.
    Channel(SessionId, ChannelId),
    /// "Close" just closes the tab.
    Private(SessionId, DmId),
    /// "Close" just leaves the view.
    ChannelList(SessionId),
    Motd(SessionId),
    /// "Close" leaves the DCC status view.
    Dcc,
    /// "Close" ends the direct connection.
    DccChat(DccChatId),
    XdccBrowser,
}

/// An action chosen from a user's right-click context menu (nick list).
#[derive(Debug, Clone)]
pub enum UserCtxAction {
    Dm(String),
    Whois(String),
    /// CTCP query (PING / TIME / VERSION).
    Ctcp(String, &'static str),
    Op {
        channel: String,
        nick: String,
        add: bool,
    },
    Voice {
        channel: String,
        nick: String,
        add: bool,
    },
    Kick {
        channel: String,
        nick: String,
    },
    /// `MODE #chan +b nick!*@*`.
    Ban {
        channel: String,
        nick: String,
    },
    /// Remove every ban-list mask matching the nick, falling back to the
    /// quick-ban form when none match.
    Unban {
        channel: String,
        nick: String,
    },
    Who(String),
    /// Prefill the input bar with `/notice <nick> ` and focus it.
    Notice(String),
}

/// Buttons in the startup rejoin-remembered-channels dialog.
#[derive(Debug, Clone, Copy)]
pub enum RejoinDialogAction {
    Rejoin,
    Skip,
}

/// Button-row actions on the Networks dialog's Servers (picker) view;
/// collected while `ui` is borrowed and handled after (handlers need
/// `&mut self`).
#[derive(Debug, Clone, Copy)]
pub enum NetworkListAction {
    Connect,
    Add,
    Edit,
    Remove,
    Cancel,
    XdccPresets,
}

/// Per-offer buttons in the DCC offers window / DCC tab.
#[derive(Debug, Clone, Copy)]
pub enum OfferAction {
    Accept(DccOfferId),
    Decline(DccOfferId),
}

impl IrcApp {
    /// Build the app, restoring settings from `config.json`. `waker` wakes
    /// the frontend's event loop when a background connection or DCC thread
    /// has something new to drain.
    pub fn new(waker: Waker) -> Self {
        let cfg = crate::config::Config::load();
        // flat fields are the GLOBAL identity; connection target is the
        // first saved server, else the flat fields (legacy configs are
        // seeded into `servers` by Config::load)
        let (nick, username, realname, password) = (
            cfg.nick.clone(),
            cfg.username.clone(),
            cfg.realname.clone(),
            cfg.password.clone(),
        );
        let (host, port, tls, auto_reconnect) = match cfg.servers.first() {
            Some(s) => (s.host.clone(), s.port.clone(), s.tls, s.auto_reconnect),
            None => (
                cfg.host.clone(),
                cfg.port.clone(),
                cfg.tls,
                cfg.auto_reconnect,
            ),
        };
        let active_server = if cfg.servers.is_empty() {
            None
        } else {
            Some(0)
        };
        let theme_mode = cfg.theme_mode();
        let servers = cfg.servers.clone();
        // land on the first-run checklist instead of popping Networks immediately
        let networks_open = false;
        let mut dcc = DccManager::new(waker.clone());
        if let Some(d) = &cfg.download_dir {
            dcc.download_dir = std::path::PathBuf::from(d);
        }
        dcc.auto_accept = cfg.dcc_auto_accept;
        dcc.track_downloads = cfg.track_downloads;
        dcc.address_setting.clone_from(&cfg.dcc_address);
        dcc.port_setting.clone_from(&cfg.dcc_ports);
        dcc.download_history =
            crate::download_history::DownloadHistoryStore::load(cfg.track_downloads);
        let history_limit = cfg.channel_history_limit();
        let channel_history = ChannelHistoryStore::load(cfg.save_channel_history);
        let xdcc_retention = crate::xdcc::retention_secs(
            cfg.xdcc_cleanup,
            cfg.xdcc_cleanup_after.clamp(1, 999),
            cfg.xdcc_cleanup_unit,
        );
        let xdcc = crate::xdcc::PackStore::load(cfg.save_xdcc_packs, xdcc_retention);
        let mut app = Self {
            nick: nick.clone(),
            username,
            realname,
            password,
            account: cfg.account.clone(),
            identity_configured: cfg.identity_configured,
            host,
            port,
            tls,
            auto_reconnect,
            status: "Not connected".into(),
            servers,
            active_server,
            server_edit: None,
            editing_index: None,
            sessions: Vec::new(),
            next_session_id: IdGen::new(),
            remembered_channels: cfg.channels_by_server.clone(),
            channel_history,
            history_save_due: None,
            settings_dirty: false,
            persistence: crate::persistence::Persistence::default(),
            next_event_session: 0,
            settings_save_due: None,
            settings_save_error: None,
            history_save_error: None,
            download_history_save_error: None,
            download_history_save_due: None,
            xdcc_save_error: None,
            xdcc_save_due: None,
            xdcc_cleanup_due: None,
            xdcc_cleanup_applied: xdcc_retention,
            attention_pending: false,
            restore_connections: cfg.last_connected_servers.clone(),
            waker,
            dcc,
            xdcc,
            xdcc_requests: Vec::new(),
            // every field sourced from `cfg` is spelled out; the rest comes
            // from UiState's own Default (see `for_test`'s matching note)
            ui: UiState {
                sidebar_open: cfg.sidebar_open,
                show_users: cfg.show_users,
                theme_mode,
                dark_theme: cfg.dark_theme,
                accent_mode: cfg.accent_mode,
                transcript_density: cfg.transcript_density,
                nav_style: cfg.nav_style,
                show_pings: cfg.show_pings,
                motd_display: cfg.motd_display,
                time_display: cfg.time_display,
                save_channel_history: cfg.save_channel_history,
                channel_history_lines: history_limit,
                auto_rejoin: cfg.auto_rejoin,
                save_xdcc_packs: cfg.save_xdcc_packs,
                xdcc_cleanup: cfg.xdcc_cleanup,
                // the range Settings offers; a hand-edited 0 would read as
                // on while cleaning nothing
                xdcc_cleanup_after: cfg.xdcc_cleanup_after.clamp(1, 999),
                xdcc_cleanup_unit: cfg.xdcc_cleanup_unit,
                ui_font: cfg.ui_font.clone(),
                ui_font_size: cfg.ui_font_size(),
                chat_font: cfg.chat_font.clone(),
                chat_font_size: cfg.chat_font_size(),
                networks_open,
                window: cfg.window,
                ..UiState::default()
            },
        };
        app.auto_connect_servers();
        // after connecting, so the status bar ends on it and a session
        // that auto-connected carries it in its Server tab
        if let Some(notice) = cfg.load_notice {
            app.status.clone_from(&notice);
            app.notify(crate::model::NoticeKind::Error, notice.clone());
            app.push_server_line(notice);
        }
        app
    }

    /// Build an app instance for unit tests (or headless embedding): no GUI
    /// context required. One preset session exists (host `irc.test`, nick
    /// `tester`). Not `#[cfg(test)]` because both frontend crates' own test
    /// suites need it too.
    pub fn for_test() -> Self {
        let mut next_session_id = IdGen::new();
        let preset_session_id = next_session_id.alloc();
        let mut app = Self {
            nick: "tester".into(),
            username: "tester".into(),
            realname: "T".into(),
            password: String::new(),
            account: String::new(),
            identity_configured: false,
            host: "irc.test".into(),
            port: "6667".into(),
            tls: false,
            auto_reconnect: false,
            status: String::new(),
            servers: Vec::new(),
            active_server: None,
            server_edit: None,
            editing_index: None,
            sessions: vec![ServerSession::new(
                preset_session_id,
                String::new(),
                "irc.test".into(),
                "6667".into(),
                false,
                Identity {
                    nick: "tester".into(),
                    username: "tester".into(),
                    realname: "T".into(),
                    password: String::new(),
                    account: String::new(),
                },
                false,
            )],
            next_session_id,
            remembered_channels: HashMap::new(),
            channel_history: ChannelHistoryStore::default(),
            history_save_due: None,
            settings_dirty: false,
            persistence: crate::persistence::Persistence::default(),
            next_event_session: 0,
            settings_save_due: None,
            settings_save_error: None,
            history_save_error: None,
            download_history_save_error: None,
            download_history_save_due: None,
            xdcc_save_error: None,
            xdcc_save_due: None,
            xdcc_cleanup_due: None,
            xdcc_cleanup_applied: None,
            attention_pending: false,
            restore_connections: Vec::new(),
            waker: Waker::noop(),
            dcc: DccManager::with_local_ip(Waker::noop(), std::net::Ipv4Addr::LOCALHOST),
            xdcc: crate::xdcc::PackStore::default(),
            xdcc_requests: Vec::new(),
            // only fields whose test value differs from UiState's Default
            // need spelling out here
            ui: UiState {
                active: Tab::Server(preset_session_id),
                sidebar_open: true,
                show_users: true,
                time_display: crate::config::TimeDisplay::Off,
                save_channel_history: true,
                channel_history_lines: 1000,
                ui_font_size: 13.0,
                chat_font_size: 12.0,
                ..UiState::default()
            },
        };
        // ServerSession::new defaults current_nick to "guest"; tests route
        // own-echo detection, user modes, DMs and fallbacks off "tester"
        app.sessions[0].current_nick = "tester".into();
        // a fixed DCC address: offers still advertise loopback, and
        // registration sends no USERHOST probe for tests to step around
        app.dcc.address_setting = "127.0.0.1".into();
        app
    }
}

#[cfg(test)]
mod tests;
