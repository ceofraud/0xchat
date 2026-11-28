//! Building blocks every navigation shell shares: nav rows with their
//! click/close/rejoin semantics, the deferred-action appliers, and the
//! per-session activity summary. Keeping them here lets Modern, Classic,
//! and Studio agree on what a row does and what "unread" means.

use eframe::egui;
use oxchat_core::app::*;
use oxchat_core::ids::{ChannelId, SessionId};
use oxchat_core::model::*;
use oxchat_core::session::ServerSession;

use crate::theme::{self, SidebarBadge};

/// Map conversation activity to the nav shells' compact visual language.
pub(crate) fn activity_badge(activity: ConversationActivity, pal: theme::Palette) -> SidebarBadge {
    match activity {
        ConversationActivity::None => SidebarBadge::None,
        ConversationActivity::Message => SidebarBadge::Dot(pal.accent),
        ConversationActivity::Mention => SidebarBadge::Dot(pal.danger),
    }
}

/// Draw one navigation row and wire up the click semantics every row in
/// both nav shells repeated by hand: left-click activates `tab`,
/// middle-click or the row's own "Close" context-menu entry apply `ctx`.
/// Shared by the rail's channel column and the classic sidebar tree
/// (`classic.rs`'s `ui_sidebar`) — `depth` (indentation) and `lead` (a
/// leading dot, e.g. the server row's connection indicator) are the only
/// real differences between the two shells' equivalent rows.
#[allow(clippy::too_many_arguments)] // one argument per independent axis of a nav row
pub(crate) fn nav_row(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    depth: u8,
    lead: Option<egui::Color32>,
    label: &str,
    badge: SidebarBadge,
    active: bool,
    tab: Tab,
    ctx: TabContext,
    activate: &mut Option<Tab>,
    ctx_action: &mut Option<TabContext>,
) {
    let resp = theme::sidebar_row(ui, pal, depth, lead, label, badge, active);
    if resp.clicked() {
        *activate = Some(tab);
    }
    // `clicked()`/`middle_clicked()` reflect different pointer buttons, so
    // checking the latter unconditionally (rather than as an `else if`)
    // changes nothing about which one wins — a single physical click can
    // only ever satisfy one of them.
    close_on_middle_or_menu(&resp, ctx, ctx_action);
}

/// [`nav_row`]'s counterpart for a [`theme::sidebar_row_icon`] row — the
/// classic sidebar footer's Transfers/XDCC Browser entries, which (unlike
/// Identity/Networks/Settings) activate a real `Tab` rather than opening a
/// dialog.
#[allow(clippy::too_many_arguments)] // one argument per independent axis of a nav row
pub(crate) fn nav_row_icon(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    icon: theme::FooterGlyph,
    label: &str,
    badge: SidebarBadge,
    active: bool,
    tab: Tab,
    ctx: TabContext,
    activate: &mut Option<Tab>,
    ctx_action: &mut Option<TabContext>,
) {
    let resp = theme::sidebar_row_icon(ui, pal, icon, label, badge, active);
    if resp.clicked() {
        *activate = Some(tab);
    }
    close_on_middle_or_menu(&resp, ctx, ctx_action);
}

/// [`nav_row`] specialized for a channel row: right-click also offers
/// "Rejoin" — a PART+JOIN resync (`IrcApp::rejoin_channel_id`) that leaves
/// the tab open, for when a channel's state (topic, modes, who's actually
/// in it) has drifted from the server's, e.g. after a netsplit the client
/// didn't fully recover from. Middle-click keeps parting the channel
/// exactly like every other nav row's; "Close" stays the menu's first item
/// (same position every other row's single-item menu has always put it at)
/// with "Rejoin" added below a separator, rather than reordered ahead of
/// it, so this doesn't quietly change what a plain right-click-then-click
/// lands on.
#[allow(clippy::too_many_arguments)] // one argument per independent axis of a nav row
pub(crate) fn channel_nav_row(
    ui: &mut egui::Ui,
    pal: theme::Palette,
    depth: u8,
    label: &str,
    badge: SidebarBadge,
    active: bool,
    tab: Tab,
    sid: SessionId,
    cid: ChannelId,
    activate: &mut Option<Tab>,
    ctx_action: &mut Option<TabContext>,
    rejoin: &mut Option<(SessionId, ChannelId)>,
) {
    let resp = theme::sidebar_row(ui, pal, depth, None, label, badge, active);
    if resp.clicked() {
        *activate = Some(tab);
    }
    if resp.middle_clicked() {
        *ctx_action = Some(TabContext::Channel(sid, cid));
    }
    resp.context_menu(|ui| {
        if ui.button("Close").clicked() {
            *ctx_action = Some(TabContext::Channel(sid, cid));
        }
        ui.separator();
        if ui.button("Rejoin").clicked() {
            *rejoin = Some((sid, cid));
        }
    });
}

/// The middle-click/"Close" context-menu half of a nav row's click
/// semantics, split out of [`nav_row`] so it also applies to a network
/// rail tile ([`theme::rail_tile`]'s response) — a widget [`nav_row`]
/// itself never draws, but which wants the exact same "Close" affordance
/// every list row gets.
pub(crate) fn close_on_middle_or_menu(
    resp: &egui::Response,
    ctx: TabContext,
    ctx_action: &mut Option<TabContext>,
) {
    if resp.middle_clicked() {
        *ctx_action = Some(ctx);
    }
    resp.context_menu(|ui| {
        if ui.button("Close").clicked() {
            *ctx_action = Some(ctx);
        }
    });
}

/// Apply a nav shell's deferred tab-activate/context-menu action, collected
/// across every [`nav_row`] drawn this frame. Every nav-shell body ends
/// with exactly this pair — egui's immediate-mode context menus can't
/// mutate `self` while a row is still being drawn, so each row only
/// records what it wants and the body applies it once, after the scroll
/// area closes.
pub(crate) fn apply_nav_actions(
    app: &mut IrcApp,
    activate: Option<Tab>,
    ctx_action: Option<TabContext>,
) {
    if let Some(tab) = activate {
        app.activate_tab(tab);
    }
    if let Some(ctx) = ctx_action {
        app.apply_tab_context(ctx);
    }
}

/// Apply a channel row's "Rejoin" action, collected the same deferred way
/// as [`apply_nav_actions`] — a right-click menu can't mutate `self` while
/// the row that opened it is still being drawn.
pub(crate) fn apply_rejoin_action(app: &mut IrcApp, rejoin: Option<(SessionId, ChannelId)>) {
    if let Some((sid, cid)) = rejoin {
        app.rejoin_channel_id(sid, cid);
    }
}

/// The dialogs a hamburger menu ([`app_menu`]) or a footer row asked to
/// open this frame, applied together by [`apply_dialog_opens`].
#[derive(Default)]
pub(crate) struct DialogOpens {
    pub identity: bool,
    pub networks: bool,
    pub prefs: bool,
}

/// The hamburger menu every nav shell opens from its "Menu" control: the
/// same rounded popup rows (`theme::popup_menu_row`) in Modern's rail,
/// Classic's sidebar footer and Studio's toolbar, so one shell's menu
/// doesn't look like a different app from another's. `with_networks` adds
/// a Networks row for the shell (Modern) that has no other Networks
/// control; the other two already show one beside the hamburger.
pub(crate) fn app_menu(
    button: &egui::Response,
    id: egui::Id,
    align: egui::RectAlign,
    pal: theme::Palette,
    with_networks: bool,
    opens: &mut DialogOpens,
) {
    egui::Popup::from_toggle_button_response(button)
        .id(id)
        .align(align)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClick)
        .show(|ui| {
            // A fixed width, not a minimum: `popup_menu_row` fills
            // `available_width`, which in a popup Area is the whole
            // screen, so a min alone let the menu stretch across the
            // window.
            ui.set_width(160.0);
            if theme::popup_menu_row(ui, pal, theme::FooterGlyph::Identity, "Identity").clicked() {
                opens.identity = true;
            }
            if with_networks
                && theme::popup_menu_row(ui, pal, theme::FooterGlyph::Networks, "Networks")
                    .clicked()
            {
                opens.networks = true;
            }
            if theme::popup_menu_row(ui, pal, theme::FooterGlyph::Settings, "Settings").clicked() {
                opens.prefs = true;
            }
        });
}

/// Apply the Identity/Networks/Settings dialog-open flags the nav shells'
/// footer rows, toolbar buttons and hamburger menus set — deferred for the
/// same reason as [`apply_nav_actions`].
pub(crate) fn apply_dialog_opens(app: &mut IrcApp, opens: DialogOpens) {
    if opens.identity {
        app.open_identity_modal();
    }
    if opens.networks {
        app.open_networks_modal();
    }
    if opens.prefs {
        app.ui.prefs_open = true;
    }
}

/// The channel-list and MOTD rows for one session — identical between
/// the Classic sidebar and the Modern channel column
/// but for `depth` (1 under Classic's server row, 0 under Modern's own
/// plain header).
pub(crate) fn channel_list_and_motd_rows(
    app: &IrcApp,
    si: usize,
    depth: u8,
    pal: theme::Palette,
    ui: &mut egui::Ui,
    activate: &mut Option<Tab>,
    ctx_action: &mut Option<TabContext>,
) {
    let s = &app.sessions[si];
    if s.channel_list_open {
        let tab = Tab::ChannelList(s.id);
        nav_row(
            ui,
            pal,
            depth,
            None,
            "Channel list",
            SidebarBadge::None,
            app.ui.active == tab,
            tab,
            TabContext::ChannelList(s.id),
            activate,
            ctx_action,
        );
    }
    if s.motd_open {
        let tab = Tab::Motd(s.id);
        nav_row(
            ui,
            pal,
            depth,
            None,
            "MOTD",
            SidebarBadge::None,
            app.ui.active == tab,
            tab,
            TabContext::Motd(s.id),
            activate,
            ctx_action,
        );
    }
}

/// One row per channel in session `si`. Same sharing rationale as
/// [`channel_list_and_motd_rows`].
#[allow(clippy::too_many_arguments)] // one argument per independent axis of a nav row
pub(crate) fn channel_rows(
    app: &IrcApp,
    si: usize,
    depth: u8,
    pal: theme::Palette,
    ui: &mut egui::Ui,
    activate: &mut Option<Tab>,
    ctx_action: &mut Option<TabContext>,
    rejoin: &mut Option<(SessionId, ChannelId)>,
) {
    let sid = app.sessions[si].id;
    for c in &app.sessions[si].channels {
        let tab = Tab::Channel(sid, c.id);
        let badge = activity_badge(c.activity, pal);
        channel_nav_row(
            ui,
            pal,
            depth,
            &c.name,
            badge,
            app.ui.active == tab,
            tab,
            sid,
            c.id,
            activate,
            ctx_action,
            rejoin,
        );
    }
}

/// One row per DM, then one per DCC chat, in session `si` — DCC chats are
/// scoped to this session rather than listed everywhere, since there is no
/// unfiltered path left to call. Same sharing rationale as
/// [`channel_list_and_motd_rows`].
pub(crate) fn dm_and_dcc_rows(
    app: &IrcApp,
    si: usize,
    depth: u8,
    pal: theme::Palette,
    ui: &mut egui::Ui,
    activate: &mut Option<Tab>,
    ctx_action: &mut Option<TabContext>,
) {
    let sid = app.sessions[si].id;
    // One reused buffer for both label kinds below: a fresh `String` per
    // row per frame is pure churn on a list that is not virtualized.
    let mut label = String::new();
    for d in &app.sessions[si].dms {
        let tab = Tab::Private(sid, d.id);
        let badge = activity_badge(d.activity, pal);
        label.clear();
        label.push('@');
        label.push_str(&d.nick);
        nav_row(
            ui,
            pal,
            depth,
            None,
            &label,
            badge,
            app.ui.active == tab,
            tab,
            TabContext::Private(sid, d.id),
            activate,
            ctx_action,
        );
    }
    for c in app.dcc.chats.iter().filter(|c| c.session == sid) {
        let tab = Tab::DccChat(c.id);
        let unread = app.unread_for(&tab);
        label.clear();
        label.push_str(&c.peer);
        label.push_str(" · dcc");
        nav_row(
            ui,
            pal,
            depth,
            Some(pal.text_faint),
            &label,
            SidebarBadge::Count(unread),
            app.ui.active == tab,
            tab,
            TabContext::DccChat(c.id),
            activate,
            ctx_action,
        );
    }
}

/// Whether `s` has a mention (paints its rail tile's badge red) or,
/// failing that, any unread activity at all (paints a plain dot) — one
/// pass over its channels/DMs, stopping the moment a mention is found
/// rather than also summing every remaining unread count that a mention
/// makes moot anyway: `rail_tile`'s badge already collapses any non-zero
/// count down to the same plain dot, discarding the exact number (see
/// `SidebarBadge::Any`).
pub(crate) fn session_activity(s: &ServerSession) -> (bool, bool) {
    if s.activity == ConversationActivity::Mention {
        return (true, true);
    }
    let mut unread = s.log.unread() > 0;
    for c in &s.channels {
        if c.activity == ConversationActivity::Mention {
            return (true, true);
        }
        unread |= c.transcript.unread() > 0;
    }
    for d in &s.dms {
        if d.activity == ConversationActivity::Mention {
            return (true, true);
        }
        unread |= d.transcript.unread() > 0;
    }
    (false, unread)
}
