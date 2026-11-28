//! Native macOS application menu. The in-window menu remains the portable
//! implementation; this module maps the same operations onto AppKit's global
//! menu bar when the app is running on macOS.

use std::sync::mpsc::{self, Receiver};

use eframe::egui;
use muda::{
    accelerator::{Accelerator, Code, CMD_OR_CTRL},
    CheckMenuItem, Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem, Submenu,
};
use objc2_app_kit::NSWindow;
use objc2_foundation::MainThreadMarker;
use oxchat_core::app::{IrcApp, MenuAction, NickServAction};
use oxchat_core::config::{NavStyle, ThemeMode};

/// The last enabled/disabled state pushed to the native menu items.
///
/// `MenuItem::set_enabled` is an Objective-C message send into AppKit, so
/// re-asserting an unchanged value once per menu item per frame is pure
/// overhead on the platform's UI thread. These mirror what AppKit was last
/// told, and `sync_and_dispatch` only crosses the boundary when a value has
/// actually changed. `None` means "never pushed", so the first frame always
/// writes through.
#[derive(Default)]
struct MenuEnabled {
    connect: Option<bool>,
    disconnect: Option<bool>,
    channel_list: Option<bool>,
    transfers: Option<bool>,
    xdcc: Option<bool>,
    nickserv: Option<bool>,
}

/// The last theme/nav-style pushed to the View menu's check items — same
/// change-detection idea as [`MenuEnabled`], just for `set_checked` instead
/// of `set_enabled`. `None` means "never pushed", so the first frame always
/// writes through.
#[derive(Default)]
struct MenuChecked {
    theme: Option<ThemeMode>,
    nav_style: Option<NavStyle>,
}

pub struct NativeMenu {
    _menu: Menu,
    events: Receiver<MenuId>,
    enabled: MenuEnabled,
    checked: MenuChecked,
    save: MenuItem,
    settings: MenuItem,
    connect: MenuItem,
    disconnect: MenuItem,
    identity: MenuItem,
    networks: MenuItem,
    channel_list: MenuItem,
    transfers: MenuItem,
    xdcc: MenuItem,
    /// Actions ▸ NickServ, enabled while the active tab's server is
    /// connected; each item maps to `MenuAction::NickServ`.
    nickserv_menu: Submenu,
    nickserv_items: Vec<(MenuId, NickServAction)>,
    command_palette: MenuItem,
    about: MenuItem,
    quit: MenuItem,
    /// The View menu's Theme submenu: one check item per [`ThemeMode`].
    theme_items: [(ThemeMode, CheckMenuItem); 4],
    /// The View menu's GUI submenu: one check item per [`NavStyle`].
    nav_items: [(NavStyle, CheckMenuItem); 3],
    /// The Connection menu's "Saved Servers" submenu — rebuilt whenever
    /// [`SavedServersFingerprint`] changes, same reasoning as the in-window
    /// menu bar's own per-server loop (`MenuBar::ui_menu_bar`): the saved
    /// list, and which entries are already connected, can change at any
    /// time. Each live item's id maps back to `MenuAction::ConnectServer`.
    saved_servers_menu: Submenu,
    saved_servers_fp: Option<SavedServersFingerprint>,
    saved_servers_items: Vec<(MenuId, usize)>,
}

/// What the Connection menu's dynamic "Saved Servers" section depends on:
/// rebuilt only when this changes, not every frame.
#[derive(PartialEq)]
struct SavedServersFingerprint(Vec<(String, bool)>);

impl SavedServersFingerprint {
    fn current(app: &IrcApp) -> Self {
        Self(
            (0..app.servers.len())
                .map(|i| {
                    (
                        oxchat_core::app::helpers::saved_server_label(&app.servers[i]),
                        app.saved_server_connected(i),
                    )
                })
                .collect(),
        )
    }
}

impl NativeMenu {
    pub fn new(ctx: egui::Context) -> muda::Result<Self> {
        // 0xchat has its own tab model and uses native windows only for
        // independent dialogs. Opting out removes AppKit's unrelated
        // "Show Tab Bar" and "Show All Tabs" commands from View.
        let mtm =
            MainThreadMarker::new().expect("`NativeMenu` is created on the macOS main thread");
        NSWindow::setAllowsAutomaticWindowTabbing(false, mtm);

        let (tx, events) = mpsc::channel();
        MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
            let _ = tx.send(event.id().clone());
            ctx.request_repaint();
        }));

        let menu = Menu::new();
        let app = Submenu::new("0xchat", true);
        let file = Submenu::new("File", true);
        let connection = Submenu::new("Connection", true);
        let actions = Submenu::new("Actions", true);

        let about = MenuItem::new("About 0xchat", true, None);
        let settings = MenuItem::new(
            "Settings…",
            true,
            Some(Accelerator::new(Some(CMD_OR_CTRL), Code::Comma)),
        );
        let save = MenuItem::new(
            "Save Settings",
            true,
            Some(Accelerator::new(Some(CMD_OR_CTRL), Code::KeyS)),
        );
        let quit = MenuItem::new(
            "Quit 0xchat",
            true,
            Some(Accelerator::new(Some(CMD_OR_CTRL), Code::KeyQ)),
        );
        let connect = MenuItem::new("Connect Active Server", true, None);
        let disconnect = MenuItem::new("Disconnect", false, None);
        let identity = MenuItem::new("Identity…", true, None);
        let networks = MenuItem::new("Networks…", true, None);
        let saved_servers_menu = Submenu::new("Saved Servers", true);
        let channel_list = MenuItem::new("Channel List", false, None);
        let transfers = MenuItem::new("Transfers", false, None);
        let xdcc = MenuItem::new("XDCC Browser", false, None);
        let nickserv_menu = Submenu::new("NickServ", false);
        let mut nickserv_items = Vec::new();
        for item in crate::bars::NICKSERV_ITEMS {
            match item {
                None => nickserv_menu.append(&PredefinedMenuItem::separator())?,
                Some((label, act)) => {
                    let item = MenuItem::new(label, true, None);
                    nickserv_items.push((item.id().clone(), act));
                    nickserv_menu.append(&item)?;
                }
            }
        }
        let command_palette = MenuItem::new(
            "Command Palette…",
            true,
            Some(Accelerator::new(Some(CMD_OR_CTRL), Code::KeyK)),
        );

        let view = Submenu::new("View", true);
        let theme_menu = Submenu::new("Theme", true);
        let theme_items =
            ThemeMode::ALL.map(|mode| (mode, CheckMenuItem::new(mode.label(), true, false, None)));
        theme_menu.append_items(
            &theme_items
                .iter()
                .map(|(_, item)| item as _)
                .collect::<Vec<_>>(),
        )?;
        let nav_menu = Submenu::new("GUI", true);
        let nav_items = NavStyle::ALL
            .map(|style| (style, CheckMenuItem::new(style.label(), true, false, None)));
        nav_menu.append_items(
            &nav_items
                .iter()
                .map(|(_, item)| item as _)
                .collect::<Vec<_>>(),
        )?;
        view.append_items(&[&theme_menu, &nav_menu])?;

        app.append_items(&[
            &about,
            &PredefinedMenuItem::separator(),
            &settings,
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::hide(None),
            &PredefinedMenuItem::hide_others(None),
            &PredefinedMenuItem::show_all(None),
            &PredefinedMenuItem::separator(),
            &quit,
        ])?;
        file.append_items(&[&save])?;
        connection.append_items(&[
            &connect,
            &disconnect,
            &PredefinedMenuItem::separator(),
            &saved_servers_menu,
            &PredefinedMenuItem::separator(),
            &identity,
            &networks,
        ])?;
        actions.append_items(&[
            &channel_list,
            &transfers,
            &xdcc,
            &PredefinedMenuItem::separator(),
            &nickserv_menu,
            &PredefinedMenuItem::separator(),
            &command_palette,
        ])?;
        menu.append_items(&[&app, &file, &connection, &actions, &view])?;
        menu.init_for_nsapp();

        Ok(Self {
            _menu: menu,
            events,
            enabled: MenuEnabled::default(),
            checked: MenuChecked::default(),
            save,
            settings,
            connect,
            disconnect,
            identity,
            networks,
            channel_list,
            transfers,
            xdcc,
            nickserv_menu,
            nickserv_items,
            command_palette,
            about,
            quit,
            theme_items,
            nav_items,
            saved_servers_menu,
            saved_servers_fp: None,
            saved_servers_items: Vec::new(),
        })
    }

    /// Rebuild `saved_servers_menu` from scratch — cheap enough (a handful
    /// of items, only when [`SavedServersFingerprint`] actually changes) to
    /// not need incremental add/remove bookkeeping.
    fn rebuild_saved_servers_menu(&mut self, app: &IrcApp) {
        while self.saved_servers_menu.remove_at(0).is_some() {}
        self.saved_servers_items.clear();
        if app.servers.is_empty() {
            let _ = self
                .saved_servers_menu
                .append(&MenuItem::new("No saved servers", false, None));
            return;
        }
        for (i, srv) in app.servers.iter().enumerate() {
            let label = oxchat_core::app::helpers::saved_server_label(srv);
            let item = MenuItem::new(label, !app.saved_server_connected(i), None);
            self.saved_servers_items.push((item.id().clone(), i));
            let _ = self.saved_servers_menu.append(&item);
        }
    }

    /// Drain pending menu picks, acting only on Quit — for the crash
    /// screen, where running any engine action on state a panic left
    /// half-updated could panic again outside the frame's guard.
    pub fn dispatch_quit_only(&mut self, ctx: &egui::Context) {
        while let Ok(id) = self.events.try_recv() {
            if id == self.quit.id() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    pub fn sync_and_dispatch(
        &mut self,
        app: &mut IrcApp,
        view: &mut crate::view::ViewState,
        ctx: &egui::Context,
    ) {
        let any_connected = app.sessions.iter().any(|session| session.connected);
        fn push(item: &MenuItem, cached: &mut Option<bool>, want: bool) {
            if *cached != Some(want) {
                item.set_enabled(want);
                *cached = Some(want);
            }
        }
        push(
            &self.connect,
            &mut self.enabled.connect,
            !app.active_server_connected(),
        );
        // a pending auto-reconnect or an attempt in flight is cancellable too
        let any_disconnectable = app
            .sessions
            .iter()
            .any(|s| s.connected || s.connecting || s.reconnect_pending);
        push(
            &self.disconnect,
            &mut self.enabled.disconnect,
            any_disconnectable,
        );
        push(
            &self.channel_list,
            &mut self.enabled.channel_list,
            any_connected,
        );
        push(&self.transfers, &mut self.enabled.transfers, any_connected);
        push(&self.xdcc, &mut self.enabled.xdcc, any_connected);
        let active_connected = app
            .active_session_index()
            .is_some_and(|si| app.sessions[si].registered);
        if self.enabled.nickserv != Some(active_connected) {
            self.nickserv_menu.set_enabled(active_connected);
            self.enabled.nickserv = Some(active_connected);
        }

        let saved_servers_fp = SavedServersFingerprint::current(app);
        if self.saved_servers_fp.as_ref() != Some(&saved_servers_fp) {
            self.rebuild_saved_servers_menu(app);
            self.saved_servers_fp = Some(saved_servers_fp);
        }
        // Whole group at once, since a check-group's members aren't
        // independent (selecting one always deselects the rest).
        if self.checked.theme != Some(app.ui.theme_mode) {
            for (mode, item) in &self.theme_items {
                item.set_checked(*mode == app.ui.theme_mode);
            }
            self.checked.theme = Some(app.ui.theme_mode);
        }
        if self.checked.nav_style != Some(app.ui.nav_style) {
            for (style, item) in &self.nav_items {
                item.set_checked(*style == app.ui.nav_style);
            }
            self.checked.nav_style = Some(app.ui.nav_style);
        }

        while let Ok(id) = self.events.try_recv() {
            // Every item whose action is also on the in-window menu bar
            // dispatches through the exact same IrcApp::apply_menu_action
            // that bar uses, rather than a second, independent copy of what
            // each one does — the two menus can no longer drift apart on
            // what "Transfers" or "Connect" actually means.
            let action = if id == self.connect.id() {
                Some(MenuAction::Connect)
            } else if id == self.disconnect.id() {
                Some(MenuAction::Disconnect)
            } else if id == self.channel_list.id() {
                Some(MenuAction::List)
            } else if id == self.transfers.id() {
                Some(MenuAction::Dcc)
            } else if id == self.xdcc.id() {
                Some(MenuAction::XdccBrowser)
            } else if id == self.save.id() {
                Some(MenuAction::SaveSettings)
            } else if id == self.about.id() {
                Some(MenuAction::About)
            } else if id == self.identity.id() {
                Some(MenuAction::ManageIdentity)
            } else if id == self.networks.id() {
                Some(MenuAction::ManageServers)
            } else if let Some((_, act)) = self
                .nickserv_items
                .iter()
                .find(|(item_id, _)| *item_id == id)
            {
                Some(MenuAction::NickServ(*act))
            } else if let Some((_, i)) = self
                .saved_servers_items
                .iter()
                .find(|(item_id, _)| *item_id == id)
            {
                Some(MenuAction::ConnectServer(*i))
            } else {
                None
            };
            if let Some(action) = action {
                app.apply_menu_action(action);
                continue;
            }
            // Items with no MenuAction equivalent: pure frontend/dialog
            // state (Settings, the command palette) or a window command
            // (Quit) rather than an engine action.
            if id == self.settings.id() {
                app.ui.prefs_open = true;
            } else if id == self.command_palette.id() {
                // the menu's ⌘K accelerator swallows the key press, so the
                // palette's own shortcut never sees it: toggle here, or ⌘K
                // could open the palette but never close it
                view.palette.toggle();
            } else if id == self.quit.id() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else if let Some((mode, _)) =
                self.theme_items.iter().find(|(_, item)| *item.id() == id)
            {
                app.ui.theme_mode = *mode;
                app.save_settings();
                // Reflects the pick immediately rather than waiting for the
                // next `sync_and_dispatch` — harmless either way since the
                // change-detection above would push the same result next
                // frame, but this keeps the checkmark from lagging a frame
                // behind a fast click.
                self.checked.theme = None;
            } else if let Some((style, _)) =
                self.nav_items.iter().find(|(_, item)| *item.id() == id)
            {
                app.ui.nav_style = *style;
                app.save_settings();
                self.checked.nav_style = None;
            }
        }
    }
}
