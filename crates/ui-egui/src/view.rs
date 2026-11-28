//! Frontend-owned view state: presentation caches and ephemeral UI state
//! that the engine never reads and never persists to `config.json`.
//! Keeps toolkit-specific state out of `oxchat_core::app::UiState`, which
//! is meant to stay frontend-agnostic.
use oxchat_core::ids::SessionId;
use oxchat_core::model::{ListSort, Tab};
use oxchat_core::xdcc::{PackSort, Sym};
use std::collections::HashMap;
use std::time::{Duration, Instant};

use eframe::egui;

/// Limits how often a view recomputes because its data changed underneath
/// it: a bot re-announcing its catalogue, a `/list` streaming in. A change
/// the user made (filter, sort) should still apply at once, so this only
/// gates the data-driven case.
#[derive(Default)]
pub struct Throttle {
    last: Option<Instant>,
}

impl Throttle {
    /// Whether a data-driven recompute may run now, at most one per
    /// `period`. When it may not, asks for a repaint once it may, so an
    /// idle window still catches up.
    pub fn ready(&self, ctx: &egui::Context, period: Duration) -> bool {
        match self.last.map(|last| last.elapsed()) {
            Some(elapsed) if elapsed < period => {
                ctx.request_repaint_after(period - elapsed);
                false
            }
            _ => true,
        }
    }

    /// Record a recompute, whatever caused it.
    pub fn mark(&mut self) {
        self.last = Some(Instant::now());
    }

    /// Pretend the last recompute was `ago` earlier than it was.
    #[cfg(test)]
    pub fn backdate(&mut self, ago: Duration) {
        self.last = self.last.and_then(|last| last.checked_sub(ago));
    }
}

/// Everything the `⌘K`/`Ctrl+K` command palette needs across frames.
/// Ephemeral — never written to `Config`, unlike the dialogs it sits
/// alongside in the nav shells' hamburger menus.
#[derive(Default)]
pub struct PaletteView {
    pub open: bool,
    pub query: String,
    pub index: usize,
}

impl PaletteView {
    /// Open the palette with a fresh query, or close it: what ⌘K/Ctrl+K
    /// does, whether it arrives as a key press or through the macOS menu.
    pub fn toggle(&mut self) {
        self.open = !self.open;
        self.query.clear();
        self.index = 0;
    }
}

/// Ephemeral state for the Studio navigation shell. The selected network is
/// only a navigation convenience; activating a tab remains the source of
/// truth for the application's active conversation.
#[derive(Default)]
pub struct StudioView {
    pub selected_network: Option<SessionId>,
    pub last_network: Option<SessionId>,
    pub last_strip_tab: Option<Tab>,
}

/// The composer and the event strip's toasts above it (`crate::bars`).
#[derive(Default)]
pub struct ComposerView {
    /// When each session's unverified-TLS toast first showed, so it fades
    /// like any other; dropped once that connection ends, so the next one
    /// warns again.
    pub tls_toasts: HashMap<SessionId, Instant>,
    /// The composer's own focusable controls, as of last frame. The input
    /// reclaims keyboard focus every frame, except from one of these — so
    /// the status chip, Send and the event strip's buttons stay reachable
    /// by keyboard.
    pub controls: Vec<egui::Id>,
    /// [`Self::controls`] being collected this frame.
    pub frame_controls: Vec<egui::Id>,
}

/// The XDCC Browser's filter/sort selection and its computed row cache.
pub struct XdccView {
    pub filter: String,
    pub network: Option<String>,
    pub sort: PackSort,
    pub asc: bool,
    /// Cache of `xdcc.packs` indices, recomputed only when `gen` drifts
    /// from the live state (mirrors `Channel::sorted_users_cache`/`_gen`).
    pub rows: Vec<usize>,
    /// `(revision, filter, network, sort, asc)` `rows` was computed from.
    /// Starts at `u64::MAX` (no real store has that revision) so the first
    /// render always recomputes even though real revisions start at 0.
    pub gen: (u64, String, Option<String>, PackSort, bool),
    /// `PackStore::eviction_revision` `rows` was computed at: once it
    /// moves, an index in `rows` may name another pack, or none.
    pub evictions: u64,
    /// Paces recomputes the store's own changes cause.
    pub refresh: Throttle,
    /// The highlighted row, as `(server, bot, pack#)` rather than an index
    /// into `xdcc.packs`, which eviction and re-sorting shift underneath.
    pub selected: Option<(Sym, Sym, u32)>,
}

impl Default for XdccView {
    fn default() -> Self {
        Self {
            filter: String::new(),
            network: None,
            sort: PackSort::LastSeen,
            asc: false,
            rows: Vec::new(),
            gen: (u64::MAX, String::new(), None, PackSort::LastSeen, false),
            evictions: 0,
            refresh: Throttle::default(),
            selected: None,
        }
    }
}

/// The channel browser's computed row cache (filter/sort come from the
/// session itself — `ServerSession::channel_filter`/`list_sort`/`list_asc`
/// — since those persist with the session, unlike the XDCC Browser's,
/// which has no per-network scope to live on).
pub struct ChannelListView {
    pub rows: Vec<usize>,
    /// `(session, revision, filter, sort, asc)` `rows` was computed from.
    /// Keying on the session id (not a position) means it can't alias a
    /// different network's cache after a session closes and another takes
    /// its slot.
    pub gen: (SessionId, u64, String, ListSort, bool),
    /// `channel_list.len()` when `rows` was computed. The list only grows
    /// or starts over, so a shorter one means `rows` names entries that
    /// are gone.
    pub len: usize,
    /// Paces recomputes while a `/list` streams in.
    pub refresh: Throttle,
    /// The highlighted row, by channel name: a re-sort or a new listing
    /// moves rows, and `gen.0` already ties the view to one session.
    pub selected: Option<String>,
}

impl Default for ChannelListView {
    fn default() -> Self {
        Self {
            rows: Vec::new(),
            gen: (
                SessionId::new(u64::MAX),
                u64::MAX,
                String::new(),
                ListSort::Users,
                false,
            ),
            len: 0,
            refresh: Throttle::default(),
            selected: None,
        }
    }
}

/// Everything this frontend renders that the engine has no business
/// knowing about. Owned by `EguiApp` alongside `SettingsTab`/`FrameLatches`.
///
/// The bold-font family name is deliberately NOT a field here: it's read
/// from nine tab-body call sites that don't otherwise touch view state, so
/// it lives in `ctx.data()` instead (see `fonts::resolved_bold_family`).
#[derive(Default)]
pub struct ViewState {
    pub palette: PaletteView,
    pub studio: StudioView,
    pub xdcc: XdccView,
    pub channel_list: ChannelListView,
    pub composer: ComposerView,
    /// What's being typed into the NickServ setup assistant.
    pub nickserv: crate::nickserv::NickServForm,
}
