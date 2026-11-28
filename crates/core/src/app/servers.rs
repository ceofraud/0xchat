//! Connect/identity/config persistence and the saved-server list
//! (add/edit/delete, connect by index).

use super::helpers::parse_auto_join;
use super::*;

/// XDCC networks and their bot channels, offered by the Networks dialog's
/// caution button: (name, host, auto-join channels). The same list as the
/// repo's dev `config.json`; all on 6697 with TLS.
pub const XDCC_PRESETS: &[(&str, &str, &str)] = &[
    (
        "Abandoned IRC",
        "irc.abandoned-irc.net",
        "#porn-hq, #zombie-warez",
    ),
    (
        "Abjects",
        "irc.abjects.net",
        "#ELITEWAREZ, #beast-xdcc, #moviegods, #tmd-moviez, #tmd-tvrips",
    ),
    ("CoreIRC", "irc.coreirc.net", "#ELITEWAREZ, #IDLEKINGS"),
    ("Rizon", "irc.rizon.net", "#1WAREZ, #ELITEWAREZ, #gabbermp3"),
    ("SceneP2P", "irc.scenep2p.net", "#0day-mp3s, #THE.SOURCE"),
    ("TerraChat EU", "eu.terrachat.cl", "#TRAFFIC"),
    ("TerraChat US", "us.terrachat.cl", "#TRAFFIC"),
    ("Undernet", "irc.undernet.org", "#All-Metal"),
];

impl IrcApp {
    /// Connect to the active selection (the flat fields): reuse a
    /// disconnected session for the same server (transcript preserved) or
    /// create a new one, then start the connection.
    pub fn do_connect(&mut self) {
        let host = self.host.trim().to_string();
        if host.is_empty() {
            self.status = "Enter a server host first.".into();
            self.notify(
                crate::model::NoticeKind::Error,
                "Enter a server host first.",
            );
            return;
        }
        let port = self.port.trim().to_string();
        let tls = self.tls;
        let ident = self.effective_identity();
        if ident.nick.is_empty() || ident.username.is_empty() {
            self.status = "Nickname and username are required.".into();
            self.notify(
                crate::model::NoticeKind::Error,
                "Nickname and username are required.",
            );
            return;
        }
        // the Server tab shows the saved server's display name
        let name = self
            .active_server_index()
            .and_then(|i| self.servers.get(i))
            .map(|s| s.name.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| host.clone());
        // reconnect an existing (disconnected) session for the same
        // server, keeping its transcript; otherwise start a new one
        let si = match self.find_reusable_session(&host, &port, tls) {
            Some(si) => {
                self.sessions[si].refresh_identity(ident, self.auto_reconnect);
                si
            }
            None => {
                let id = self.alloc_session_id();
                self.sessions.push(ServerSession::new(
                    id,
                    name,
                    host.clone(),
                    port,
                    tls,
                    ident.clone(),
                    self.auto_reconnect,
                ));
                self.sessions.len() - 1
            }
        };
        // the session inherits the saved entry's auto-join channels — JOIN
        // on every registration (fresh connect, reconnect, dialog)
        let auto_join = self
            .active_server_index()
            .and_then(|i| self.servers.get(i))
            .map(|s| parse_auto_join(&s.auto_join))
            .unwrap_or_default();
        self.sessions[si].auto_join = auto_join;
        // identify with the saved server's NickServ password once registered
        let (nickserv_password, nickserv_account) = self
            .active_server_index()
            .and_then(|i| self.servers.get(i))
            .map(|s| {
                (
                    s.nickserv_password.clone(),
                    s.nickserv_account.trim().to_string(),
                )
            })
            .unwrap_or_default();
        self.sessions[si].nickserv_password = nickserv_password;
        self.sessions[si].nickserv_account = nickserv_account;
        // only a saved server can ask for this; the flat fields and a quick
        // connect keep the verified-else-unverified fallback
        self.sessions[si].require_valid_cert = self
            .active_server_index()
            .and_then(|i| self.servers.get(i))
            .is_some_and(|s| s.require_valid_cert);
        let remembered = self.remembered_channels.clone();
        self.sessions[si].do_connect(&self.waker, &remembered, self.ui.auto_rejoin);
        // show this session's log immediately: the connect runs in the
        // background, so what lands here is the live attempt (registration
        // numerics, any failure) — what the user needs after asking to connect
        self.activate_tab(Tab::Server(self.sessions[si].id));
    }

    pub fn identity(&self) -> Identity {
        Identity {
            nick: self.nick.trim().to_string(),
            username: self.username.trim().to_string(),
            realname: self.realname.trim().to_string(),
            password: self.password.clone(),
            account: self.account.trim().to_string(),
        }
    }

    /// The active saved server's own identity when its override checkbox
    /// is set; `None` when it follows the global identity (or no server is
    /// active) — the caller falls back to [`IrcApp::identity`].
    pub fn override_identity_for_active(&self) -> Option<Identity> {
        let srv = self
            .active_server_index()
            .and_then(|i| self.servers.get(i))?;
        if !srv.override_identity {
            return None;
        }
        Some(Identity {
            nick: srv.nick.trim().to_string(),
            username: srv.username.trim().to_string(),
            realname: srv.realname.trim().to_string(),
            password: srv.password.clone(),
            account: srv.account.trim().to_string(),
        })
    }

    /// The identity used by the next `do_connect`: the active saved
    /// server's own identity when it overrides, else the global identity.
    pub fn effective_identity(&self) -> Identity {
        self.override_identity_for_active()
            .unwrap_or_else(|| self.identity())
    }

    /// The `Config` equivalent of the current in-memory settings (global
    /// identity, active connection target, saved server list).
    pub fn current_config(&self) -> crate::config::Config {
        crate::config::Config {
            nick: self.nick.trim().to_string(),
            username: self.username.trim().to_string(),
            realname: self.realname.trim().to_string(),
            password: self.password.clone(),
            account: self.account.trim().to_string(),
            identity_configured: self.identity_configured,
            host: self.host.trim().to_string(),
            port: self.port.trim().to_string(),
            tls: self.tls,
            auto_reconnect: self.auto_reconnect,
            // mirrored from theme_mode (not read back from itself) so an
            // older build reading this file still gets a sensible dark/
            // light bool regardless of which control last set it
            light_theme: self.ui.theme_mode == crate::config::ThemeMode::Light,
            theme: Some(self.ui.theme_mode),
            dark_theme: self.ui.dark_theme,
            accent_mode: self.ui.accent_mode,
            transcript_density: self.ui.transcript_density,
            nav_style: self.ui.nav_style,
            show_pings: self.ui.show_pings,
            motd_display: self.ui.motd_display,
            channels_by_server: self.remembered_channels.clone(),
            servers: self.servers.clone(),
            window: self.ui.window,
            sidebar_open: self.ui.sidebar_open,
            show_users: self.ui.show_users,
            download_dir: Some(self.dcc.download_dir.display().to_string()),
            dcc_auto_accept: self.dcc.auto_accept,
            track_downloads: self.dcc.track_downloads,
            save_xdcc_packs: self.ui.save_xdcc_packs,
            xdcc_cleanup: self.ui.xdcc_cleanup,
            xdcc_cleanup_after: self.ui.xdcc_cleanup_after,
            xdcc_cleanup_unit: self.ui.xdcc_cleanup_unit,
            dcc_address: self.dcc.address_setting.trim().to_string(),
            dcc_ports: self.dcc.port_setting.trim().to_string(),
            time_display: self.ui.time_display,
            save_channel_history: self.ui.save_channel_history,
            auto_rejoin: self.ui.auto_rejoin,
            channel_history_lines: self.ui.channel_history_lines,
            ui_font: self.ui.ui_font.clone(),
            ui_font_size: self.ui.ui_font_size,
            chat_font: self.ui.chat_font.clone(),
            chat_font_size: self.ui.chat_font_size,
            // live-connected sessions if any, else keep whatever's still
            // pending in restore_connections rather than wiping it — this
            // runs on every settings save (identity edits, window-geometry
            // debounce, …), not just exit, so without the fallback a save
            // landing before the user clicks "Restore Connections" would
            // silently erase the offer
            last_connected_servers: {
                let live: Vec<String> = self
                    .sessions
                    .iter()
                    .filter(|s| s.connected || s.registered)
                    .map(|s| format!("{}:{}", s.host, s.port))
                    .collect();
                if live.is_empty() {
                    self.restore_connections.clone()
                } else {
                    live
                }
            },
            load_notice: None,
        }
    }

    /// Record that the user has explicitly settled their identity (the
    /// Save button in the Identity dialog) — read by the first-run
    /// checklist's step 1. Typing alone doesn't count: fields save on
    /// every keystroke, but a keystroke isn't a decision.
    pub fn mark_identity_configured(&mut self) {
        self.identity_configured = true;
    }

    /// The index of the server to connect to on a generic Connect: the
    /// active one, or the first saved one.
    pub fn active_server_index(&self) -> Option<usize> {
        match self.active_server {
            Some(i) if i < self.servers.len() => Some(i),
            _ if self.servers.is_empty() => None,
            _ => Some(0),
        }
    }

    /// Copy a saved server's CONNECTION fields into the active selection
    /// and mark it active. The identity is NOT copied — the flat fields
    /// stay the GLOBAL identity; whether this server overrides is resolved
    /// at connect time.
    pub fn load_server_into_active(&mut self, idx: usize) {
        let Some(srv) = self.servers.get(idx).cloned() else {
            return;
        };
        self.host = srv.host;
        self.port = srv.port;
        self.tls = srv.tls;
        self.auto_reconnect = srv.auto_reconnect;
        self.active_server = Some(idx);
    }

    /// Connect to a saved server: load it as active, then connect.
    pub fn connect_to_server(&mut self, idx: usize) {
        self.load_server_into_active(idx);
        self.do_connect();
    }

    /// Connect to every saved server with `auto_connect` set, called once
    /// from [`Self::new`] — independent of the opt-in "Restore
    /// Connections" checklist step, which only fires from a user click.
    /// Indices collected first since [`Self::connect_to_server`] needs
    /// `&mut self` while a live `.iter()` would still borrow it.
    pub fn auto_connect_servers(&mut self) {
        let indices: Vec<usize> = self
            .servers
            .iter()
            .enumerate()
            .filter(|(_, s)| s.auto_connect)
            .map(|(i, _)| i)
            .collect();
        for idx in indices {
            self.connect_to_server(idx);
        }
    }

    /// Connect to the server selected in the Networks dialog's dropdown.
    /// Commits a pending edit first if one exists, so Connect uses what's
    /// on screen; invalid entries are reported in the status bar without
    /// connecting, dialog left open to fix. Ordinarily just connects to
    /// the dropdown selection and closes the dialog behind it.
    pub fn connect_selected_server(&mut self) {
        if self.server_edit.is_some() {
            if !self.apply_server_edit() {
                self.status =
                "A server needs at least a host (plus a nickname when overriding the global identity)."
                    .into();
                return;
            }
            self.save_settings();
        }
        if let Some(i) = self.active_server_index() {
            self.connect_to_server(i);
            self.ui.networks_open = false;
        }
    }

    /// Connect straight to an address typed into Quick Connect, bypassing
    /// the saved-server list. An ad hoc address has no saved profile, so —
    /// unlike [`Self::connect_to_server`] — this always uses the global
    /// identity and joins nothing automatically. Closes the Networks
    /// dialog and switches to the new session's server log on success.
    pub fn quick_connect(&mut self, addr: &crate::quick_connect::QuickAddress) {
        let ident = self.identity();
        if ident.nick.is_empty() || ident.username.is_empty() {
            self.status = "Nickname and username are required.".into();
            self.notify(
                crate::model::NoticeKind::Error,
                "Nickname and username are required.",
            );
            return;
        }
        let port = addr.port.to_string();
        let si = match self.find_reusable_session(&addr.host, &port, addr.tls) {
            Some(si) => {
                self.sessions[si].refresh_identity(ident, self.auto_reconnect);
                si
            }
            None => {
                let id = self.alloc_session_id();
                self.sessions.push(ServerSession::new(
                    id,
                    addr.host.clone(),
                    addr.host.clone(),
                    port,
                    addr.tls,
                    ident,
                    self.auto_reconnect,
                ));
                self.sessions.len() - 1
            }
        };
        // an ad hoc address has no setting for it: keep the fallback
        self.sessions[si].require_valid_cert = false;
        let remembered = self.remembered_channels.clone();
        self.sessions[si].do_connect(&self.waker, &remembered, self.ui.auto_rejoin);
        self.activate_tab(Tab::Server(self.sessions[si].id));
        self.ui.quick_connect_open = false;
        self.ui.quick_connect_input.clear();
        self.ui.networks_open = false;
    }

    /// Reconnect to every server remembered from the app's last exit (the
    /// "Restore Connections" checklist step). Channels rejoin through the
    /// normal remembered-channels dialog as each reconnects, like a manual
    /// reconnect would.
    pub fn restore_connections(&mut self) {
        let keys = std::mem::take(&mut self.restore_connections);
        for key in keys {
            if let Some(idx) = self
                .servers
                .iter()
                .position(|s| format!("{}:{}", s.host, s.port) == key)
            {
                self.connect_to_server(idx);
            }
        }
    }

    /// Connect to the active server (the last one used, or the first saved).
    pub fn connect_active_server(&mut self) {
        let Some(idx) = self.active_server_index() else {
            self.activate_tab(Tab::Connect);
            self.status = "Add a server first (Networks…).".into();
            self.notify(
                crate::model::NoticeKind::Error,
                "Add a server first (Networks…).",
            );
            return;
        };
        self.connect_to_server(idx);
    }

    /// Open the editor for a new server (`None`) or an existing one.
    pub fn begin_server_edit(&mut self, idx: Option<usize>) {
        self.editing_index = idx;
        self.server_edit = Some(match idx {
            Some(i) => self.servers.get(i).cloned().unwrap_or_default(),
            // a new server starts from the global identity (override off),
            // so checking "override" shows the global values ready to tweak
            None => ServerEntry {
                override_identity: false,
                nick: self.nick.clone(),
                username: self.username.clone(),
                realname: self.realname.clone(),
                password: self.password.clone(),
                account: self.account.clone(),
                ..ServerEntry::default()
            },
        });
    }

    /// Commit the editor buffer into the saved list (no persistence — the
    /// caller saves). Returns `false` when invalid (missing host or nick),
    /// leaving the editor open.
    pub fn apply_server_edit(&mut self) -> bool {
        let Some(edit) = self.server_edit.clone() else {
            return false;
        };
        // a host is always required; a nick only when overriding identity
        if edit.host.trim().is_empty() || (edit.override_identity && edit.nick.trim().is_empty()) {
            return false;
        }
        // a session for this server picks up a changed NickServ password
        // on its next (re)connect, the automatic one included
        for s in &mut self.sessions {
            if s.host.trim() == edit.host.trim()
                && s.port.trim() == edit.port.trim()
                && s.tls == edit.tls
            {
                s.nickserv_password.clone_from(&edit.nickserv_password);
                s.nickserv_account = edit.nickserv_account.trim().to_string();
            }
        }
        let saved_index = match self.editing_index {
            Some(i) if i < self.servers.len() => {
                self.servers[i] = edit;
                i
            }
            _ => {
                self.servers.push(edit);
                self.servers.len() - 1
            }
        };
        // selection follows the saved entry, so the details pane (and the
        // Connection menu) keep pointing at what was just edited/added
        self.active_server = Some(saved_index);
        self.server_edit = None;
        self.editing_index = None;
        true
    }

    /// Append the [`XDCC_PRESETS`] networks to the saved list, using the
    /// global identity, skipping any whose host is already saved (no
    /// persistence — the caller saves). Returns how many were added.
    pub fn add_xdcc_presets(&mut self) -> usize {
        let mut added = 0;
        for &(name, host, channels) in XDCC_PRESETS {
            if self
                .servers
                .iter()
                .any(|s| s.host.trim().eq_ignore_ascii_case(host))
            {
                continue;
            }
            self.servers.push(ServerEntry {
                name: name.into(),
                host: host.into(),
                auto_join: channels.into(),
                auto_reconnect: true,
                // as in config.json, which predates the field: fall back to
                // an unverified connection (and its toast) rather than refuse
                require_valid_cert: false,
                override_identity: false,
                nick: self.nick.clone(),
                username: self.username.clone(),
                realname: self.realname.clone(),
                ..ServerEntry::default()
            });
            added += 1;
        }
        if added > 0 && self.active_server.is_none() {
            self.active_server = Some(0);
        }
        added
    }

    /// Discard the editor buffer without saving, returning the Networks
    /// dialog to its Servers picker view.
    pub fn cancel_server_edit(&mut self) {
        self.server_edit = None;
        self.editing_index = None;
    }

    /// Remove a saved server and fix up the active selection / open editor.
    pub fn delete_server(&mut self, idx: usize) {
        if idx >= self.servers.len() {
            return;
        }
        self.servers.remove(idx);
        if let Some(a) = self.active_server {
            if a == idx {
                // the next entry slid into its slot (clamped if it was last)
                self.active_server = if self.servers.is_empty() {
                    None
                } else {
                    Some(a.min(self.servers.len() - 1))
                };
            } else if a > idx {
                self.active_server = Some(a - 1);
            }
        }
        if let Some(e) = self.editing_index {
            if e == idx {
                self.server_edit = None;
                self.editing_index = None;
            } else if e > idx {
                self.editing_index = Some(e - 1);
                // the buffer still holds the entry that slid into the
                // deleted slot — reload it so Save can't overwrite the wrong server
                self.server_edit = self.servers.get(e - 1).cloned();
            }
        }
    }
}
