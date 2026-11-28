//! The RPC surface: one `match` from method name to engine operation.
//!
//! Every method returns JSON. Actions return `{"ok":true}` (or a small
//! result object); the data requests return the data itself.

use std::collections::HashSet;
use std::time::Instant;

use irc_proto::palette;
use oxchat_core::app::moderation::{moderation_item_enabled, ModItem};
use oxchat_core::app::{IrcApp, MenuAction, NickServAction, UserCtxAction};
use oxchat_core::config::{
    AccentMode, DarkTheme, FontChoice, MotdDisplay, NavStyle, RetentionUnit, ThemeMode,
    TimeDisplay, TranscriptDensity,
};
use oxchat_core::format::{
    body_start_chars, channel_mentions, command_matches, nick_span, nick_span_for, style_body,
    style_head, style_message, BaseColors, NickSlot, RenderPrefs,
};
use oxchat_core::ids::{DccOfferId, DccTransferId};
use oxchat_core::model::{compute_list_view, ListSort, NoticeKind, Tab};
use oxchat_core::transcript::now_secs;
use oxchat_core::transcript::rows::{local_day, summarize_events, Drift, GroupOpts, Row};
use oxchat_core::xdcc::{compute_view, PackSort};
use serde_json::{json, Value};

use crate::json::{bool_arg, runs_json, str_arg, tab_from, u64_arg, utf16_at};
use crate::{snapshot, Engine};

const OK: fn() -> Value = || json!({"ok": true});

pub fn dispatch(e: &mut Engine, method: &str, a: &Value) -> Value {
    if e.down && method != "shutdown" {
        return Value::Null;
    }
    match method {
        // ---- lifecycle ----
        "tick" => tick(e),
        "set_system" => {
            e.system_dark = bool_arg(a, "dark");
            if let Some(off) = a.get("utcOffset").and_then(Value::as_i64) {
                e.app.ui.utc_offset_secs = off as i32;
            }
            OK()
        }
        "shutdown" => {
            shutdown(&mut e.app);
            e.down = true;
            OK()
        }
        "save_settings" => {
            e.app.save_settings();
            OK()
        }

        // ---- navigation ----
        "activate" => {
            if let Some(tab) = tab_from(a.get("tab").unwrap_or(&Value::Null)) {
                e.app.activate_tab(tab);
            }
            OK()
        }
        "close_tab" => {
            if let Some(tab) = tab_from(a.get("tab").unwrap_or(&Value::Null)) {
                use oxchat_core::app::TabContext as C;
                let ctx = match tab {
                    Tab::Server(s) => Some(C::Server(s)),
                    Tab::Channel(s, c) => Some(C::Channel(s, c)),
                    Tab::Private(s, d) => Some(C::Private(s, d)),
                    Tab::ChannelList(s) => Some(C::ChannelList(s)),
                    Tab::Motd(s) => Some(C::Motd(s)),
                    Tab::Dcc => Some(C::Dcc),
                    Tab::DccChat(d) => Some(C::DccChat(d)),
                    Tab::XdccBrowser => Some(C::XdccBrowser),
                    Tab::Connect => None,
                };
                if let Some(ctx) = ctx {
                    e.app.apply_tab_context(ctx);
                }
            }
            OK()
        }
        "rejoin_channel" => {
            if let Some(Tab::Channel(s, c)) = tab_from(a.get("tab").unwrap_or(&Value::Null)) {
                e.app.rejoin_channel_id(s, c);
            }
            OK()
        }
        "menu" => {
            let app = &mut e.app;
            match str_arg(a, "action") {
                "connect" => app.apply_menu_action(MenuAction::Connect),
                "connect_server" => {
                    if let Some(i) = u64_arg(a, "index") {
                        app.apply_menu_action(MenuAction::ConnectServer(i as usize));
                    }
                }
                "disconnect" => app.apply_menu_action(MenuAction::Disconnect),
                "list" => app.apply_menu_action(MenuAction::List),
                "dcc" => app.apply_menu_action(MenuAction::Dcc),
                "xdcc" => app.apply_menu_action(MenuAction::XdccBrowser),
                "about" => app.apply_menu_action(MenuAction::About),
                "nickserv_register" => app.nickserv_menu(NickServAction::Register),
                "nickserv_identify" => app.nickserv_menu(NickServAction::Identify),
                "nickserv_verify" => app.nickserv_menu(NickServAction::Verify),
                "nickserv_info" => app.nickserv_menu(NickServAction::Info),
                "nickserv_logout" => app.nickserv_menu(NickServAction::Logout),
                "nickserv_help" => app.nickserv_menu(NickServAction::Help),
                "identity" => app.open_identity_modal(),
                "networks" => app.open_networks_modal(),
                "prefs" => app.ui.prefs_open = true,
                "restore" => app.restore_connections(),
                "save" => app.save_settings(),
                _ => {}
            }
            OK()
        }
        "close_modal" => {
            let app = &mut e.app;
            match str_arg(a, "name") {
                "identity" => app.ui.identity_open = false,
                "networks" => {
                    app.ui.networks_open = false;
                    app.server_edit = None;
                    app.editing_index = None;
                    app.ui.confirm_remove_server = false;
                    app.ui.confirm_xdcc_presets = false;
                }
                "prefs" => app.ui.prefs_open = false,
                "about" => app.ui.show_about = false,
                _ => {}
            }
            OK()
        }

        // ---- composer ----
        "submit" => {
            e.app.ui.input = str_arg(a, "text").to_string();
            e.app.handle_input();
            OK()
        }
        "input_changed" => {
            e.app.ui.input = str_arg(a, "text").to_string();
            e.app.refresh_command_completion();
            let app = &e.app;
            json!({
                "cmdMatches": app.ui.cmd_matches.iter().map(|c| json!({"name": c.name, "usage": c.usage, "help": c.help})).collect::<Vec<_>>(),
                "cmdIndex": app.ui.cmd_index,
            })
        }
        "cmd_move" => {
            e.app.move_command_selection(bool_arg(a, "back"));
            json!({"cmdIndex": e.app.ui.cmd_index})
        }
        "cmd_accept" => {
            if let Some(i) = u64_arg(a, "index") {
                e.app.ui.cmd_index = i as usize;
            }
            e.app.accept_command_completion();
            json!({"text": e.app.ui.input})
        }
        "cmd_dismiss" => {
            e.app.ui.cmd_dismissed_at = Some(str_arg(a, "text").to_string());
            e.app.ui.cmd_matches.clear();
            OK()
        }
        "tab_complete" => {
            e.app.ui.input = str_arg(a, "text").to_string();
            e.app.cycle_tab_completion(bool_arg(a, "back"));
            json!({"text": e.app.ui.input})
        }
        "history" => {
            e.app.ui.input = str_arg(a, "text").to_string();
            match str_arg(a, "dir") {
                "prev" => e.app.history_prev(),
                "next" => e.app.history_next(),
                "cancel" => e.app.history_cancel(),
                "select" => e
                    .app
                    .history_select(u64_arg(a, "index").unwrap_or(0) as usize),
                _ => {}
            }
            json!({"text": e.app.ui.input})
        }
        "prefill" => {
            e.app.prefill_command(str_arg(a, "text"));
            json!({"text": e.app.ui.input})
        }
        "insert_nick" => {
            e.app.ui.input = str_arg(a, "text").to_string();
            e.app.insert_nick_into_input(str_arg(a, "nick"));
            json!({"text": e.app.ui.input})
        }
        "slash_commands" => json!(command_matches("")
            .iter()
            .map(|c| json!({"name": c.name, "usage": c.usage, "help": c.help}))
            .collect::<Vec<_>>()),

        // ---- content ----
        "transcript" => transcript(e, a),
        "toggle_run" => {
            if let Some(tab) = tab_from(a.get("tab").unwrap_or(&Value::Null)) {
                if let Some(abs) = u64_arg(a, "abs") {
                    let set = e.expanded.entry(tab).or_default();
                    if !set.remove(&abs) {
                        set.insert(abs);
                    }
                    e.rows.remove(&tab);
                }
            }
            OK()
        }
        "users" => users(e, a),
        "user_action" => {
            user_action(e, a);
            OK()
        }
        "join" => {
            e.app.join_channel(str_arg(a, "name"));
            OK()
        }
        "dismiss" => {
            // whois / whowas / who / motd for the active tab's session
            let active = e.app.ui.active;
            if let Some(sid) = oxchat_core::model::tab_session(&active) {
                if let Some(s) = e.app.session_mut(sid) {
                    match str_arg(a, "what") {
                        "whois" => s.last_whois = None,
                        "whowas" => s.last_whowas = None,
                        "who" => {
                            s.who_rows.clear();
                            s.who_dropped = 0;
                        }
                        "motd" => s.motd.clear(),
                        _ => {}
                    }
                }
            }
            OK()
        }
        "invite" => {
            if let Some(sid) = u64_arg(a, "session") {
                let sid = oxchat_core::ids::SessionId::new(sid);
                let i = u64_arg(a, "index").unwrap_or(0) as usize;
                if bool_arg(a, "accept") {
                    let chan = e
                        .app
                        .session(sid)
                        .and_then(|s| s.pending_invites.get(i))
                        .map(|inv| inv.channel.clone());
                    // on the invite's own network, not the active one
                    if let Some(chan) = chan {
                        e.app.join_channel_on(sid, &chan);
                    }
                }
                if let Some(s) = e.app.session_mut(sid) {
                    if i < s.pending_invites.len() {
                        s.pending_invites.remove(i);
                    }
                }
            }
            OK()
        }
        "channel_list" => channel_list(e, a),
        "channel_list_set" => {
            if let Some(sid) = u64_arg(a, "session") {
                if let Some(s) = e.app.session_mut(oxchat_core::ids::SessionId::new(sid)) {
                    if let Some(f) = a.get("filter").and_then(Value::as_str) {
                        s.channel_filter = f.to_string();
                    }
                    if let Some(sort) = a.get("sort").and_then(Value::as_str) {
                        s.list_sort = match sort {
                            "name" => ListSort::Name,
                            "topic" => ListSort::Topic,
                            _ => ListSort::Users,
                        };
                    }
                    if let Some(asc) = a.get("asc").and_then(Value::as_bool) {
                        s.list_asc = asc;
                    }
                }
            }
            OK()
        }
        "xdcc_view" => xdcc_view(e, a),
        "xdcc_request" => {
            // by identity: eviction moves packs, so a table position the
            // frontend saw earlier may name a different pack by now
            let (server, bot) = (str_arg(a, "server"), str_arg(a, "bot"));
            let pack = u64_arg(a, "pack");
            let found = e.app.xdcc.packs.iter().position(|p| {
                &*p.server == server && &*p.bot == bot && Some(u64::from(p.pack)) == pack
            });
            if let Some(i) = found {
                e.app.request_xdcc_pack(i);
            }
            json!({"ok": found.is_some()})
        }
        "confirm_redownload" => {
            e.app.confirm_redownload(bool_arg(a, "yes"));
            OK()
        }
        "confirm_xdcc_join" => {
            e.app.confirm_xdcc_join(bool_arg(a, "yes"));
            OK()
        }

        // ---- DCC ----
        "dcc" => {
            let app = &mut e.app;
            let tid = || DccTransferId::new(u64_arg(a, "id").unwrap_or(u64::MAX));
            let oid = || DccOfferId::new(u64_arg(a, "id").unwrap_or(u64::MAX));
            match str_arg(a, "op") {
                "accept" => app.accept_dcc_offer(oid()),
                "decline" => app.decline_dcc_offer(oid()),
                "cancel" => app.dcc.cancel_transfer(tid()),
                "remove" => app.dcc.remove_transfer(tid()),
                "clear" => app.dcc.clear_finished(),
                "retry" => {
                    app.retry_transfer(tid());
                }
                _ => {}
            }
            OK()
        }

        // ---- toasts ----
        "dismiss_notice" => {
            if let Some(id) = u64_arg(a, "id") {
                e.app.dismiss_notice(id);
            }
            OK()
        }
        "dismiss_alert" => {
            if let Some(sid) = u64_arg(a, "session") {
                if let Some(s) = e.app.session_mut(oxchat_core::ids::SessionId::new(sid)) {
                    s.alert = None;
                }
            }
            OK()
        }
        "reconnect_now" => {
            if let Some(sid) = u64_arg(a, "session") {
                if let Some(si) = e.app.session_index(oxchat_core::ids::SessionId::new(sid)) {
                    e.app.reconnect_now(si);
                }
            }
            OK()
        }
        "nickserv_open" => {
            if let Some(sid) = u64_arg(a, "session") {
                e.app
                    .open_nickserv_setup(oxchat_core::ids::SessionId::new(sid));
            }
            OK()
        }
        "nickserv_submit" => {
            e.app.nickserv_setup_submit(
                bool_arg(a, "register"),
                str_arg(a, "account"),
                str_arg(a, "password"),
                str_arg(a, "email"),
            );
            OK()
        }
        "nickserv_verify" => {
            e.app.nickserv_setup_verify(str_arg(a, "code"));
            OK()
        }
        "nickserv_save" => {
            e.app.nickserv_setup_save_anyway();
            OK()
        }
        "nickserv_back" => {
            e.app.nickserv_setup_back();
            OK()
        }
        "nickserv_close" => {
            e.app.close_nickserv_setup();
            OK()
        }
        "disconnect_session" => {
            if let Some(sid) = u64_arg(a, "session") {
                if let Some(s) = e.app.session_mut(oxchat_core::ids::SessionId::new(sid)) {
                    s.disconnect();
                }
            }
            OK()
        }

        // ---- rejoin dialog ----
        "rejoin_set" => {
            if let (Some(sid), Some(i)) = (u64_arg(a, "session"), u64_arg(a, "index")) {
                if let Some(s) = e.app.session_mut(oxchat_core::ids::SessionId::new(sid)) {
                    if let Some(c) = s.rejoin_choices.get_mut(i as usize) {
                        c.1 = bool_arg(a, "on");
                    }
                }
            }
            OK()
        }
        "rejoin_answer" => {
            if let Some(sid) = u64_arg(a, "session") {
                let sid = oxchat_core::ids::SessionId::new(sid);
                if let Some(si) = e.app.session_index(sid) {
                    let (sessions, mut g) = e.app.global_mut();
                    let s = &mut sessions[si];
                    s.show_rejoin_dialog = false;
                    if bool_arg(a, "rejoin") {
                        let chosen = s.chosen_rejoin_channels();
                        s.queue_rejoin(chosen, &mut g);
                    }
                }
            }
            OK()
        }

        // ---- networks / identity / settings ----
        "identity_edit" => {
            set_identity(&mut e.app, a);
            e.app.settings_dirty = true;
            OK()
        }
        "identity_save" => {
            let app = &mut e.app;
            set_identity(app, a);
            app.mark_identity_configured();
            app.save_settings();
            app.ui.identity_open = false;
            OK()
        }
        "server_select" => {
            if let Some(i) = u64_arg(a, "index") {
                if (i as usize) < e.app.servers.len() && e.app.active_server != Some(i as usize) {
                    e.app.active_server = Some(i as usize);
                    e.app.ui.confirm_remove_server = false;
                }
            }
            OK()
        }
        "server_chip" => {
            // Quick Access chip: connect unless it already is
            if let Some(i) = u64_arg(a, "index") {
                let i = i as usize;
                e.app.ui.confirm_remove_server = false;
                if e.app.saved_server_connected(i) {
                    e.app.active_server = Some(i);
                } else {
                    e.app.connect_to_server(i);
                    e.app.ui.networks_open = false;
                }
            }
            OK()
        }
        "server_connect_selected" => {
            e.app.connect_selected_server();
            OK()
        }
        "server_begin_edit" => {
            let idx = u64_arg(a, "index").map(|i| i as usize);
            let idx = if bool_arg(a, "selected") {
                e.app.active_server_index()
            } else {
                idx
            };
            e.app.begin_server_edit(idx);
            OK()
        }
        "server_edit_set" => {
            if let Some(v) = a.get("entry") {
                if let Ok(entry) =
                    serde_json::from_value::<oxchat_core::config::ServerEntry>(v.clone())
                {
                    if e.app.server_edit.is_some() {
                        e.app.server_edit = Some(entry);
                    }
                }
            }
            OK()
        }
        "server_apply" => {
            if e.app.apply_server_edit() {
                e.app.save_settings();
                json!({"ok": true})
            } else {
                e.app.status = "A server needs at least a host (plus a nickname when overriding the global identity).".into();
                json!({"ok": false, "error": e.app.status})
            }
        }
        "server_cancel" => {
            e.app.cancel_server_edit();
            OK()
        }
        "server_remove_ask" => {
            e.app.ui.confirm_remove_server = bool_arg(a, "on");
            OK()
        }
        "server_remove_confirm" => {
            if let Some(i) = e.app.active_server_index() {
                e.app.delete_server(i);
                e.app.save_settings();
            }
            e.app.ui.confirm_remove_server = false;
            OK()
        }
        "presets_ask" => {
            e.app.ui.confirm_remove_server = false;
            e.app.ui.confirm_xdcc_presets = bool_arg(a, "on");
            json!({"names": oxchat_core::app::XDCC_PRESETS.iter().map(|p| p.0).collect::<Vec<_>>()})
        }
        "presets_confirm" => {
            let added = e.app.add_xdcc_presets();
            if added > 0 {
                e.app.save_settings();
            }
            let text = match added {
                0 => "The XDCC servers are already in the list".to_string(),
                1 => "Added 1 XDCC server".to_string(),
                n => format!("Added {n} XDCC servers"),
            };
            e.app.notify(NoticeKind::Info, text);
            e.app.ui.confirm_xdcc_presets = false;
            OK()
        }
        "presets_names" => json!(oxchat_core::app::XDCC_PRESETS
            .iter()
            .map(|p| p.0)
            .collect::<Vec<_>>()),
        "quick_toggle" => {
            e.app.ui.quick_connect_open = !e.app.ui.quick_connect_open;
            OK()
        }
        "quick_parse" => match oxchat_core::quick_connect::parse_address(str_arg(a, "text")) {
            Some(addr) => json!({"host": addr.host, "port": addr.port, "tls": addr.tls}),
            None => Value::Null,
        },
        "quick_connect" => {
            if let Some(addr) = oxchat_core::quick_connect::parse_address(str_arg(a, "text")) {
                e.app.quick_connect(&addr);
            }
            OK()
        }
        "set_pref" => {
            set_pref(
                &mut e.app,
                str_arg(a, "key"),
                a.get("value").unwrap_or(&Value::Null),
            );
            OK()
        }
        "dcc_info" => {
            let (ip, from) = e.app.dcc.advertised_ip();
            use oxchat_core::dcc::AdvertisedFrom;
            json!({
                "ip": ip.to_string(),
                "from": match from {
                    AdvertisedFrom::Setting => "as set above",
                    AdvertisedFrom::Server => "as the IRC server sees you",
                    AdvertisedFrom::Local => "this computer's own address",
                },
                "addressValid": oxchat_core::dcc::parse_dcc_address(&e.app.dcc.address_setting).is_ok(),
                "portsValid": oxchat_core::dcc::parse_port_range(&e.app.dcc.port_setting).is_ok(),
            })
        }
        _ => json!({"error": format!("unknown method {method}")}),
    }
}

fn tick(e: &mut Engine) -> Value {
    let hints = e.app.tick();
    // drop the row caches of tabs that closed (ids are never reused)
    let app = &e.app;
    e.rows.retain(|tab, _| app.transcript_for(tab).is_some());
    e.expanded
        .retain(|tab, _| app.transcript_for(tab).is_some());
    e.repaint_after_ms = hints.repaint_after.map(|d| d.as_millis() as u64);
    e.attention |= hints.request_user_attention;
    snapshot::build(e)
}

/// Mirrors the egui frontend's `on_exit_impl`.
fn shutdown(app: &mut IrcApp) {
    use oxchat_core::dcc::DccTransferStatus;
    use std::time::Duration;
    app.ui.window_save_due = None;
    app.flush_channel_history();
    app.flush_download_history();
    app.flush_xdcc_packs();
    app.save_settings_quiet();
    if !app.flush_persistence(Duration::from_secs(5)) {
        oxchat_core::paths::log_crash(
            "shutdown: persistence did not finish successfully within five seconds",
        );
    }
    for s in &mut app.sessions {
        s.disconnect();
    }
    let deadline = Instant::now() + Duration::from_secs(5);
    for session in &mut app.sessions {
        if let Some(connection) = &mut session.conn {
            if !connection.shutdown(deadline.saturating_duration_since(Instant::now())) {
                oxchat_core::paths::log_crash(
                    "shutdown: IRC worker did not finish before deadline",
                );
            }
        }
    }
    while let Some(id) = app.dcc.chats.first().map(|c| c.id) {
        app.dcc.remove_chat(id);
    }
    let running: Vec<_> = app
        .dcc
        .transfers
        .iter()
        .filter(|t| {
            matches!(
                t.status,
                DccTransferStatus::Waiting
                    | DccTransferStatus::Connecting
                    | DccTransferStatus::Active
            )
        })
        .map(|t| t.id)
        .collect();
    for id in running {
        app.dcc.cancel_transfer(id);
    }
    if !app.dcc.shutdown(Duration::from_secs(5)) {
        oxchat_core::paths::log_crash("shutdown: DCC workers did not finish within five seconds");
    }
}

/// The Identity dialog's fields, shared by its live edit and its Save.
fn set_identity(app: &mut IrcApp, a: &Value) {
    let s = |k: &str| str_arg(a, k).to_string();
    app.nick = s("nick");
    app.username = s("username");
    app.realname = s("realname");
    app.password = s("password");
    app.account = s("account");
}

fn font_choice(v: &Value) -> Option<FontChoice> {
    let family = v.get("family")?.as_str()?.to_string();
    Some(FontChoice {
        family,
        path: None,
        index: 0,
        bold_path: None,
        bold_index: 0,
        bold: v.get("bold").and_then(Value::as_bool).unwrap_or(false),
        italic: v.get("italic").and_then(Value::as_bool).unwrap_or(false),
    })
}

fn set_pref(app: &mut IrcApp, key: &str, v: &Value) {
    let s = v.as_str().unwrap_or("");
    let b = v.as_bool().unwrap_or(false);
    let mut immediate = true;
    match key {
        "themeMode" => {
            app.ui.theme_mode = match s {
                "dark" => ThemeMode::Dark,
                "light" => ThemeMode::Light,
                "darcula" => ThemeMode::Darcula,
                _ => ThemeMode::System,
            }
        }
        "darkTheme" => {
            app.ui.dark_theme = if s == "default" {
                DarkTheme::Default
            } else {
                DarkTheme::Darcula
            }
        }
        "accentMode" => {
            app.ui.accent_mode = if s == "system" {
                AccentMode::System
            } else {
                AccentMode::Brand
            }
        }
        "density" => {
            app.ui.transcript_density = if s == "modern" {
                TranscriptDensity::Modern
            } else {
                TranscriptDensity::Classic
            }
        }
        "navStyle" => {
            app.ui.nav_style = match s {
                "classic" => NavStyle::Classic,
                "studio" => NavStyle::Studio,
                _ => NavStyle::Modern,
            }
        }
        "uiFont" => app.ui.ui_font = font_choice(v),
        "chatFont" => app.ui.chat_font = font_choice(v),
        "uiFontSize" => app.ui.ui_font_size = v.as_f64().unwrap_or(13.0).clamp(8.0, 32.0) as f32,
        "chatFontSize" => {
            app.ui.chat_font_size = v.as_f64().unwrap_or(12.0).clamp(8.0, 32.0) as f32
        }
        "sidebarOpen" => app.ui.sidebar_open = b,
        "showUsers" => app.ui.show_users = b,
        "showPings" => app.ui.show_pings = b,
        "motdDisplay" => {
            app.ui.motd_display = match s {
                "panel" => MotdDisplay::Panel,
                "tab" => MotdDisplay::Tab,
                _ => MotdDisplay::Inline,
            }
        }
        "timeDisplay" => {
            app.ui.time_display = match s {
                "off" => TimeDisplay::Off,
                "short" => TimeDisplay::Short,
                _ => TimeDisplay::Seconds,
            }
        }
        "autoRejoin" => app.ui.auto_rejoin = b,
        "saveChannelHistory" => app.ui.save_channel_history = b,
        "channelHistoryLines" => {
            app.ui.channel_history_lines = (v.as_u64().unwrap_or(1000) as usize).clamp(50, 5000)
        }
        "downloadDir" => app.dcc.download_dir = std::path::PathBuf::from(s),
        "dccAutoAccept" => app.dcc.auto_accept = b,
        "trackDownloads" => app.dcc.track_downloads = b,
        "saveXdccPacks" => app.ui.save_xdcc_packs = b,
        "xdccCleanup" => app.ui.xdcc_cleanup = b,
        "xdccCleanupAfter" => {
            app.ui.xdcc_cleanup_after = v.as_u64().unwrap_or(7).clamp(1, 999) as u32
        }
        "xdccCleanupUnit" => {
            app.ui.xdcc_cleanup_unit = if s == "hours" {
                RetentionUnit::Hours
            } else {
                RetentionUnit::Days
            }
        }
        "dccAddress" => {
            app.dcc.address_setting = s.to_string();
            immediate = false;
        }
        "dccPorts" => {
            app.dcc.port_setting = s.to_string();
            immediate = false;
        }
        _ => return,
    }
    if immediate {
        app.save_settings();
    } else {
        app.settings_dirty = true;
    }
}

// ---------------------------------------------------------------- transcript

fn group_opts(app: &IrcApp, tab: &Tab) -> GroupOpts {
    let (me_folded, casemapping) = oxchat_core::model::tab_session(tab)
        .and_then(|sid| app.session(sid))
        .map(|s| {
            (
                oxchat_core::format::fold_str(&s.current_nick, s.casemapping_mode()),
                s.casemapping_mode(),
            )
        })
        .unwrap_or_default();
    let unread_mark = app
        .ui
        .unread_mark
        .as_ref()
        .filter(|(t, _)| t == tab)
        .map(|(_, a)| *a);
    GroupOpts {
        density: app.ui.transcript_density,
        utc_offset_secs: app.ui.utc_offset_secs,
        group_window_secs: 300,
        me_folded,
        casemapping,
        unread_mark,
    }
}

/// A row's identity: unique where `abs` isn't — a day or unread divider
/// shares its `abs` with the message below it. Ascends in row order (the
/// unread divider is built above the day divider), which `after` and the
/// frontend's `firstKey` cut rely on.
fn row_key(abs: u64, row: Row) -> u64 {
    let slot = match row {
        Row::UnreadDivider { .. } => 0,
        Row::DayDivider { .. } => 1,
        _ => 2,
    };
    abs * 4 + slot
}

fn day_label(day: i64, today: i64) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    if day == today {
        "Today".into()
    } else if day == today - 1 {
        "Yesterday".into()
    } else {
        let (y, m, d) = oxchat_core::format::civil_from_days(day);
        format!("{} {d}, {y}", MONTHS[(m.clamp(1, 12) - 1) as usize])
    }
}

fn plain_text(runs: &[irc_proto::mirc::StyledRun]) -> String {
    runs.iter().map(|r| r.text.as_str()).collect()
}

fn spans_json(spans: Vec<(usize, usize, String)>, text: &str, offset_chars: usize) -> Value {
    Value::Array(
        spans
            .into_iter()
            .map(|(start, len, name)| {
                let s16 = utf16_at(text, offset_chars + start);
                let e16 = utf16_at(text, offset_chars + start + len);
                json!({"start": s16, "len": e16 - s16, "name": name})
            })
            .collect(),
    )
}

fn transcript(e: &mut Engine, a: &Value) -> Value {
    let Some(tab) = tab_from(a.get("tab").unwrap_or(&Value::Null)) else {
        return json!({"rows": []});
    };
    let limit = u64_arg(a, "limit").unwrap_or(400) as usize;
    let pal = palette::palette(snapshot::variant(&e.app, e.system_dark));
    let prefs = RenderPrefs {
        time_display: e.app.ui.time_display,
        utc_offset_secs: e.app.ui.utc_offset_secs,
        dark: pal.dark,
    };
    let base = BaseColors {
        default: pal.text,
        weak: pal.text_muted,
    };
    let opts = group_opts(&e.app, &tab);
    let Engine {
        app,
        rows,
        expanded,
        ..
    } = e;
    let empty = HashSet::new();
    let expanded = expanded.get(&tab).unwrap_or(&empty);

    let Some(t) = app.transcript_for(&tab) else {
        return json!({"rows": [], "total": 0});
    };
    let model = rows.entry(tab).or_default();
    // Rows before index `rewritten` changed in place under keys the caller
    // may already hold (a rebuild rewrites all of them; a front drop the
    // structures it cut into), so an `after` request covering them needs
    // the whole window instead.
    let rewritten = match model.drift(t, &opts) {
        Drift::None => 0,
        Drift::Appended => {
            model.append(t, &opts, expanded);
            0
        }
        Drift::FrontDropped => match model.drop_front(t, &opts, expanded) {
            Some(patch) => {
                // may also have grown
                if model.drift(t, &opts) == Drift::Appended {
                    model.append(t, &opts, expanded);
                }
                patch.reinserted
            }
            None => {
                model.rebuild(t, &opts, expanded);
                usize::MAX
            }
        },
        Drift::Rebuild => {
            model.rebuild(t, &opts, expanded);
            usize::MAX
        }
    };

    let rows = model.rows();
    // never open the window mid-group or just below a divider: the first
    // row shown carries its author (and its day/unread divider)
    let mut first = rows.len().saturating_sub(limit);
    while first > 0 && matches!(rows[first], Row::Cont { .. }) {
        first -= 1;
    }
    while first > 0
        && matches!(
            rows[first - 1],
            Row::DayDivider { .. } | Row::UnreadDivider { .. }
        )
        && rows[first - 1].msg() == rows[first].msg()
    {
        first -= 1;
    }
    // `after`: the caller already holds every row keyed below it, so only
    // the rest is styled and sent (the row at `after` itself may have grown)
    let full = first < rewritten;
    let after = if full {
        0
    } else {
        u64_arg(a, "after").unwrap_or(0)
    };
    let first_key = rows.get(first).map_or(0, |&r| row_key(model.abs(r), r));
    let today = local_day(now_secs(), opts.utc_offset_secs);
    let mut out = Vec::new();
    for &row in &rows[first..] {
        let abs = model.abs(row);
        let key = row_key(abs, row);
        if key < after {
            continue;
        }
        let msg = t.get(row.msg());
        out.push(match row {
            Row::DayDivider { msg: m } => {
                let day = t
                    .get(m as usize)
                    .map_or(0, |m| local_day(m.at, opts.utc_offset_secs));
                json!({"k": "day", "abs": abs, "key": key, "label": day_label(day, today)})
            }
            Row::UnreadDivider { .. } => json!({"k": "unread", "abs": abs, "key": key}),
            Row::EventRun { msg: m, len } => {
                let bodies = (m as usize..(m + len) as usize)
                    .filter_map(|i| t.get(i))
                    .map(|m| &*m.body);
                json!({"k": "run", "abs": abs, "key": key, "label": summarize_events(bodies), "len": len})
            }
            Row::Flat { mention, .. } | Row::Head { mention, .. } | Row::Cont { mention, .. } => {
                let Some(msg) = msg else { continue };
                let is_head = matches!(row, Row::Head { .. });
                let is_cont = matches!(row, Row::Cont { .. });
                let mut o = serde_json::Map::new();
                o.insert("abs".into(), json!(abs));
                o.insert("key".into(), json!(key));
                o.insert("mention".into(), json!(mention));
                if is_head {
                    let head = style_head(msg, &base, &prefs);
                    let htext = plain_text(&head);
                    let body = style_body(msg, &base, &prefs);
                    o.insert("k".into(), json!("head"));
                    o.insert("head".into(), runs_json(&head));
                    o.insert("runs".into(), runs_json(&body));
                    if let Some((s, l, n)) = nick_span_for(msg, &prefs, NickSlot::Header) {
                        o.insert(
                            "nick".into(),
                            spans_json(vec![(s, l, n.to_string())], &htext, 0),
                        );
                    }
                    let btext = plain_text(&body);
                    o.insert(
                        "channels".into(),
                        spans_json(channel_mentions(&msg.body), &btext, 0),
                    );
                } else if is_cont {
                    let body = style_body(msg, &base, &prefs);
                    let btext = plain_text(&body);
                    o.insert("k".into(), json!("cont"));
                    o.insert("runs".into(), runs_json(&body));
                    o.insert(
                        "channels".into(),
                        spans_json(channel_mentions(&msg.body), &btext, 0),
                    );
                } else {
                    let runs = style_message(msg, &base, &prefs);
                    let text = plain_text(&runs);
                    o.insert("k".into(), json!("flat"));
                    o.insert("runs".into(), runs_json(&runs));
                    if let Some((s, l, n)) = nick_span(msg, &prefs) {
                        o.insert(
                            "nick".into(),
                            spans_json(vec![(s, l, n.to_string())], &text, 0),
                        );
                    }
                    let start = body_start_chars(msg, &prefs);
                    let mut chans = channel_mentions(&msg.body);
                    for c in &mut chans {
                        c.0 += start;
                    }
                    o.insert("channels".into(), spans_json(chans, &text, 0));
                }
                Value::Object(o)
            }
        });
    }
    json!({
        "rows": out,
        "firstKey": first_key,
        "full": after == 0,
        "after": after,
        "total": t.total_ever(),
        "dropped": t.dropped(),
        "more": first > 0,
        "rowCount": rows.len(),
    })
}

// -------------------------------------------------------------------- users

fn users(e: &mut Engine, a: &Value) -> Value {
    let (Some(sid), Some(cid)) = (u64_arg(a, "s"), u64_arg(a, "c")) else {
        return json!({"users": []});
    };
    let sid = oxchat_core::ids::SessionId::new(sid);
    let cid = oxchat_core::ids::ChannelId::new(cid);
    let Some(si) = e.app.session_index(sid) else {
        return json!({"users": []});
    };
    let Some(ci) = e.app.sessions[si].channel_position(cid) else {
        return json!({"users": []});
    };
    e.app.refresh_user_sort(si, ci);
    let mine = e.app.own_channel_modes(si, ci);
    let s = &e.app.sessions[si];
    let ch = &s.channels[ci];
    // which moderation items the menu enables for each member, from the
    // engine's own rules: bit order matches MOD_ITEMS
    const MOD_ITEMS: [ModItem; 7] = [
        ModItem::Op,
        ModItem::Deop,
        ModItem::Voice,
        ModItem::Devoice,
        ModItem::Kick,
        ModItem::Ban,
        ModItem::Unban,
    ];
    let allowed = |target: &[char]| -> u32 {
        MOD_ITEMS
            .iter()
            .enumerate()
            .filter(|(_, &item)| moderation_item_enabled(item, &s.prefix_table, &mine, target))
            .map(|(i, _)| 1 << i)
            .sum()
    };
    let rows: Vec<Value> = ch
        .sorted_users_cache
        .iter()
        .filter_map(|&i| ch.users.get(i as usize))
        .map(|u| {
            json!([
                u.display_with(&s.prefix_table),
                u.nick,
                allowed(&u.modes),
                u.away,
                u.account
            ])
        })
        .collect();
    json!({"users": rows, "gen": ch.users_generation, "nick": s.current_nick})
}

fn user_action(e: &mut Engine, a: &Value) {
    let Some(sid) = u64_arg(a, "s") else { return };
    let Some(si) = e.app.session_index(oxchat_core::ids::SessionId::new(sid)) else {
        return;
    };
    let nick = str_arg(a, "nick").to_string();
    let channel = str_arg(a, "channel").to_string();
    let act = match str_arg(a, "type") {
        "dm" => UserCtxAction::Dm(nick),
        "whois" => UserCtxAction::Whois(nick),
        "who" => UserCtxAction::Who(nick),
        "notice" => UserCtxAction::Notice(nick),
        "ctcp" => {
            let kind = match str_arg(a, "kind") {
                "PING" => "PING",
                "TIME" => "TIME",
                _ => "VERSION",
            };
            UserCtxAction::Ctcp(nick, kind)
        }
        "op" => UserCtxAction::Op {
            channel,
            nick,
            add: bool_arg(a, "add"),
        },
        "voice" => UserCtxAction::Voice {
            channel,
            nick,
            add: bool_arg(a, "add"),
        },
        "kick" => UserCtxAction::Kick { channel, nick },
        "ban" => UserCtxAction::Ban { channel, nick },
        "unban" => UserCtxAction::Unban { channel, nick },
        _ => return,
    };
    e.app.apply_user_context(si, act);
}

// ------------------------------------------------------------ channel list

fn has_format(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c,
            '\u{2}' | '\u{3}' | '\u{f}' | '\u{16}' | '\u{1d}' | '\u{1f}'
        )
    })
}

fn channel_list(e: &mut Engine, a: &Value) -> Value {
    let Some(sid) = u64_arg(a, "session") else {
        return json!({"rows": []});
    };
    let pal = palette::palette(snapshot::variant(&e.app, e.system_dark));
    let Some(s) = e.app.session(oxchat_core::ids::SessionId::new(sid)) else {
        return json!({"rows": []});
    };
    let view = compute_list_view(&s.channel_list, &s.channel_filter, s.list_sort, s.list_asc);
    let limit = u64_arg(a, "limit").unwrap_or(30000) as usize;
    let rows: Vec<Value> = view
        .iter()
        .take(limit)
        .map(|&i| {
            let en = &s.channel_list[i];
            let mut o = json!({"name": en.name, "users": en.users, "modes": en.modes});
            let m = o.as_object_mut().unwrap();
            if has_format(&en.topic) {
                m.insert(
                    "topicRuns".into(),
                    runs_json(&irc_proto::mirc::runs_from_mirc(
                        &en.topic, pal.text, pal.dark, false,
                    )),
                );
            } else {
                m.insert("topic".into(), json!(en.topic));
            }
            o
        })
        .collect();
    json!({"rows": rows, "total": view.len(), "all": s.channel_list.len()})
}

// -------------------------------------------------------------------- xdcc

fn pack_sort(s: &str) -> PackSort {
    match s {
        "pack" => PackSort::Pack,
        "size" => PackSort::Size,
        "gets" => PackSort::Gets,
        "age" => PackSort::Age,
        "lastSeen" => PackSort::LastSeen,
        "server" => PackSort::Server,
        "channel" => PackSort::Channel,
        "bot" => PackSort::Bot,
        _ => PackSort::Filename,
    }
}

fn xdcc_view(e: &mut Engine, a: &Value) -> Value {
    let network = a
        .get("network")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let view = compute_view(
        &e.app.xdcc.packs,
        str_arg(a, "filter"),
        network,
        pack_sort(str_arg(a, "sort")),
        a.get("asc").and_then(Value::as_bool).unwrap_or(true),
    );
    let limit = u64_arg(a, "limit").unwrap_or(20000) as usize;
    let tracking = e.app.dcc.track_downloads;
    let now = now_secs() as u64;
    let rows: Vec<Value> = view
        .iter()
        .take(limit)
        .map(|&i| {
            let p = &e.app.xdcc.packs[i];
            json!({
                "index": i, "pack": p.pack, "filename": p.filename, "size": &*p.size,
                "gets": p.gets,
                "age": oxchat_core::xdcc::humanize_age(now.saturating_sub(p.first_seen)),
                "lastSeen": format!("{} ago", oxchat_core::xdcc::humanize_age(now.saturating_sub(p.last_seen))),
                "server": &*p.server, "network": &*p.network, "channel": &*p.channel, "bot": &*p.bot,
                "downloaded": tracking && e.app.dcc.download_history.contains(&p.filename),
            })
        })
        .collect();
    json!({"rows": rows, "total": view.len(), "all": e.app.xdcc.packs.len(), "tracking": tracking})
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxchat_core::transcript::rows::RowModel;
    use oxchat_core::transcript::Transcript;

    #[test]
    fn row_keys_ascend_through_coinciding_dividers() {
        // the unread mark lands on the first message of a new day, so its
        // message carries both dividers
        let mut t = Transcript::default();
        t.chat(0, "a", "yesterday");
        t.chat(86_400, "b", "today");
        let opts = GroupOpts {
            density: TranscriptDensity::Modern,
            utc_offset_secs: 0,
            group_window_secs: 300,
            me_folded: String::new(),
            casemapping: 0,
            unread_mark: Some(1),
        };
        let mut m = RowModel::default();
        m.rebuild(&t, &opts, &HashSet::new());
        let keys: Vec<u64> = m.rows().iter().map(|&r| row_key(m.abs(r), r)).collect();
        assert_eq!(m.rows().len(), 4, "{:?}", m.rows());
        assert!(keys.windows(2).all(|w| w[0] < w[1]), "{keys:?}");
    }
}
