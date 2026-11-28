//! The state snapshot the Swift frontend renders from.
//!
//! Small and cheap enough to build on every wake: navigation, status,
//! toasts, dialogs and a per-tab `detail`. Anything that scales with
//! traffic (transcript rows, the member list, the channel list, the pack
//! table) is *not* here; the snapshot carries a revision number for each
//! and the frontend asks for the data when the number moves.

use std::time::{Duration, Instant};

use irc_proto::color::Rgb;
use irc_proto::palette::{self, Variant};
use oxchat_core::app::helpers::{session_row_state, session_status_color, tls_badge};
use oxchat_core::app::{IrcApp, NickServStep};
use oxchat_core::config::{
    AccentMode, DarkTheme, MotdDisplay, NavStyle, ThemeMode, TimeDisplay, TranscriptDensity,
};
use oxchat_core::dcc::{DccDirection, DccOfferKind, DccTransferStatus};
use oxchat_core::format::{clip_mirc_codes, runs_from_mirc, unix_ts_string, usermodes_display};
use oxchat_core::model::{
    tab_is_app_level, AlertKind, ConversationActivity, NoticeKind, Tab, WhoisInfo,
};
use serde_json::{json, Value};

use crate::json::{hex, runs_json, tab_json};
use crate::Engine;

/// How long an info toast stays up, fade included.
const NOTICE_LIFE: Duration = Duration::from_secs(3);

/// The theme variant the window should currently wear.
pub fn variant(app: &IrcApp, system_dark: bool) -> Variant {
    let dark = match app.ui.theme_mode {
        ThemeMode::System => system_dark,
        ThemeMode::Dark | ThemeMode::Darcula => true,
        ThemeMode::Light => false,
    };
    if app.ui.theme_mode == ThemeMode::Darcula {
        Variant::Darcula
    } else if !dark {
        Variant::Light
    } else if app.ui.dark_theme == DarkTheme::Darcula {
        Variant::Darcula
    } else {
        Variant::Dark
    }
}

fn palette_json(app: &IrcApp, v: Variant) -> Value {
    let p = palette::palette(v);
    let (accent, on_accent) = match app.ui.accent_mode {
        AccentMode::Brand if v == Variant::Darcula => (palette::DARCULA_COPPER, p.on_accent),
        _ => (p.accent, p.on_accent),
    };
    json!({
        "variant": match v { Variant::Light => "light", Variant::Dark => "dark", Variant::Darcula => "darcula" },
        "dark": p.dark,
        "systemAccent": matches!(app.ui.accent_mode, AccentMode::System) && v != Variant::Darcula,
        "bg": hex(p.bg), "surface": hex(p.surface), "raised": hex(p.raised), "sel": hex(p.sel),
        "well": hex(p.well), "border": hex(p.border), "borderStrong": hex(p.border_strong),
        "text": hex(p.text), "textMuted": hex(p.text_muted), "textFaint": hex(p.text_faint),
        "accent": hex(accent), "onAccent": hex(on_accent),
        "success": hex(p.success), "warning": hex(p.warning), "danger": hex(p.danger),
    })
}

fn activity(a: ConversationActivity) -> &'static str {
    match a {
        ConversationActivity::None => "none",
        ConversationActivity::Message => "message",
        ConversationActivity::Mention => "mention",
    }
}

pub fn nav_style_name(n: NavStyle) -> &'static str {
    match n {
        NavStyle::Modern => "modern",
        NavStyle::Classic => "classic",
        NavStyle::Studio => "studio",
    }
}

fn prefs_json(app: &IrcApp) -> Value {
    let ui = &app.ui;
    let font = |f: &Option<oxchat_core::config::FontChoice>| {
        f.as_ref()
            .map(|f| json!({"family": f.family, "bold": f.bold, "italic": f.italic}))
    };
    json!({
        "navStyle": nav_style_name(ui.nav_style),
        "themeMode": match ui.theme_mode {
            ThemeMode::System => "system", ThemeMode::Dark => "dark",
            ThemeMode::Light => "light", ThemeMode::Darcula => "darcula" },
        "darkTheme": match ui.dark_theme { DarkTheme::Default => "default", DarkTheme::Darcula => "darcula" },
        "accentMode": match ui.accent_mode { AccentMode::Brand => "brand", AccentMode::System => "system" },
        "density": match ui.transcript_density { TranscriptDensity::Modern => "modern", TranscriptDensity::Classic => "classic" },
        "timeDisplay": match ui.time_display { TimeDisplay::Off => "off", TimeDisplay::Short => "short", TimeDisplay::Seconds => "seconds" },
        "motdDisplay": match ui.motd_display { MotdDisplay::Panel => "panel", MotdDisplay::Tab => "tab", MotdDisplay::Inline => "inline" },
        "showPings": ui.show_pings,
        "sidebarOpen": ui.sidebar_open,
        "showUsers": ui.show_users,
        "saveChannelHistory": ui.save_channel_history,
        "channelHistoryLines": ui.channel_history_lines,
        "autoRejoin": ui.auto_rejoin,
        "uiFont": font(&ui.ui_font),
        "uiFontSize": ui.ui_font_size,
        "chatFont": font(&ui.chat_font),
        "chatFontSize": ui.chat_font_size,
        "downloadDir": app.dcc.download_dir.display().to_string(),
        "dccAutoAccept": app.dcc.auto_accept,
        "trackDownloads": app.dcc.track_downloads,
        "saveXdccPacks": ui.save_xdcc_packs,
        "xdccCleanup": ui.xdcc_cleanup,
        "xdccCleanupAfter": ui.xdcc_cleanup_after,
        "xdccCleanupUnit": ui.xdcc_cleanup_unit.label(),
        "dccAddress": app.dcc.address_setting,
        "dccPorts": app.dcc.port_setting,
        "autoReconnect": app.auto_reconnect,
    })
}

/// One tint per session, as the egui rail computes them: the network's
/// stable name hash, probed forward past tints a visible tile already took.
fn session_tints(app: &IrcApp, dark: bool) -> Vec<Rgb> {
    let table = if dark {
        irc_proto::mirc::NICK_COLORS_DARK
    } else {
        irc_proto::mirc::NICK_COLORS_LIGHT
    };
    let rgb = |i: usize| Rgb::new(table[i].0, table[i].1, table[i].2);
    let mut taken = vec![false; table.len()];
    let mut out = Vec::with_capacity(app.sessions.len());
    for si in 0..app.sessions.len() {
        let wanted = irc_proto::mirc::nick_color(app.session_label(si), dark);
        let start = (0..table.len()).find(|&i| rgb(i) == wanted).unwrap_or(0);
        if !oxchat_core::app::helpers::has_tabs(&app.sessions[si]) {
            out.push(rgb(start));
            continue;
        }
        let slot = (0..table.len())
            .map(|step| (start + step) % table.len())
            .find(|&i| !taken[i])
            .unwrap_or(start);
        taken[slot] = true;
        out.push(rgb(slot));
    }
    out
}

fn session_json(app: &IrcApp, si: usize, now: Instant, tint: Rgb) -> Value {
    let s = &app.sessions[si];
    let variant_color = session_status_color(s);
    let channels: Vec<Value> = s
        .channels
        .iter()
        .map(|c| {
            json!({
                "id": c.id.get(), "name": c.name,
                "activity": activity(c.activity),
                "unread": c.transcript.unread(),
                "users": c.users.len(),
            })
        })
        .collect();
    let dms: Vec<Value> = s
        .dms
        .iter()
        .map(|d| {
            json!({
                "id": d.id.get(), "nick": d.nick,
                "activity": activity(d.activity),
                "unread": d.transcript.unread(),
            })
        })
        .collect();
    let chats: Vec<Value> = app
        .dcc
        .chats
        .iter()
        .filter(|c| c.session == s.id)
        .map(|c| json!({"id": c.id.get(), "peer": c.peer, "unread": app.dcc.unread(c.id)}))
        .collect();
    let reconnecting = s.reconnect_pending || (s.connecting && s.reconnect_attempts > 0);
    let (mut activity_mention, mut activity_unread) = (
        s.activity == ConversationActivity::Mention,
        s.log.unread() > 0,
    );
    for c in &s.channels {
        activity_mention |= c.activity == ConversationActivity::Mention;
        activity_unread |= c.transcript.unread() > 0;
    }
    for d in &s.dms {
        activity_mention |= d.activity == ConversationActivity::Mention;
        activity_unread |= d.transcript.unread() > 0;
    }
    json!({
        "id": s.id.get(),
        "label": app.session_label(si),
        "host": s.host.trim(), "port": s.port.trim(), "tls": s.tls,
        "tlsBadge": tls_badge(s.tls, s.tls_unverified),
        "tlsUnverified": s.tls_unverified,
        "state": session_row_state(s),
        "statusColor": hex(variant_color),
        "statusError": s.status.starts_with("Error:"),
        "connected": s.connected, "connecting": s.connecting, "registered": s.registered,
        "reconnecting": reconnecting,
        "visible": oxchat_core::app::helpers::has_tabs(s),
        "nick": s.current_nick,
        "modes": if s.usermodes.is_empty() { String::new() } else { usermodes_display(&s.usermodes) },
        "away": s.away,
        "lagMs": s.lag_at(now).map(|l| l.as_millis() as u64),
        "activity": activity(s.activity),
        "unread": s.log.unread(),
        "anyUnread": activity_unread,
        "anyMention": activity_mention,
        "channels": channels, "dms": dms, "dccChats": chats,
        "channelListOpen": s.channel_list_open && s.connected,
        "motdOpen": s.motd_open && s.connected,
        "status": s.status,
        "tint": hex(tint),
    })
}

fn whois_json(w: &WhoisInfo, dark: bool, text: Rgb) -> Value {
    json!({
        "nick": w.nick, "user": w.user, "host": w.host,
        "realname": runs_json(&runs_from_mirc(&w.realname, text, dark, false)),
        "server": w.server, "serverInfo": w.server_info, "channels": w.channels,
        "idleSecs": w.idle_secs, "away": w.away, "operator": w.operator,
    })
}

/// What the active tab needs besides its transcript.
fn detail_json(app: &IrcApp, pal: &palette::Palette, now: Instant) -> Value {
    let tab = app.ui.active;
    let dark = pal.dark;
    let session = oxchat_core::model::tab_session(&tab).and_then(|sid| app.session(sid));
    let mut d = serde_json::Map::new();

    if let Some(s) = session {
        // WHOIS/WHOWAS/WHO answer where the query was asked from.
        if s.who_target == Some(tab) {
            d.insert(
                "whois".into(),
                s.last_whois
                    .as_ref()
                    .map_or(Value::Null, |w| whois_json(w, dark, pal.text)),
            );
            d.insert(
                "whowas".into(),
                s.last_whowas
                    .as_ref()
                    .map_or(Value::Null, |w| whois_json(w, dark, pal.text)),
            );
            d.insert(
                "who".into(),
                json!({
                    "dropped": s.who_dropped,
                    "rows": s.who_rows.iter().map(|e| json!({
                        "nick": e.nick, "userhost": format!("{}@{}", e.user, e.host),
                        "server": e.server, "flags": e.flags,
                        "realname": runs_json(&runs_from_mirc(&e.realname, pal.text, dark, false)),
                    })).collect::<Vec<_>>(),
                }),
            );
        }
    }

    match tab {
        Tab::Server(sid) => {
            if let Some(si) = app.session_index(sid) {
                let s = &app.sessions[si];
                let motd_lines: Vec<Value> = if app.ui.motd_display == MotdDisplay::Panel {
                    s.motd
                        .iter()
                        .map(|l| runs_json(&runs_from_mirc(l, pal.text, dark, false)))
                        .collect()
                } else {
                    Vec::new()
                };
                d.insert("motd".into(), Value::Array(motd_lines));
                d.insert(
                    "invites".into(),
                    json!(s
                        .pending_invites
                        .iter()
                        .map(|i| json!({"from": i.from, "channel": i.channel}))
                        .collect::<Vec<_>>()),
                );
            }
        }
        Tab::Motd(sid) => {
            if let Some(s) = app.session(sid) {
                d.insert(
                    "motd".into(),
                    json!(s
                        .motd
                        .iter()
                        .map(|l| runs_json(&runs_from_mirc(l, pal.text, dark, false)))
                        .collect::<Vec<_>>()),
                );
            }
        }
        Tab::Channel(sid, cid) => {
            if let Some(c) = app.session(sid).and_then(|s| s.channel_by_id(cid)) {
                d.insert("name".into(), json!(c.name));
                d.insert("modes".into(), json!(c.modes));
                d.insert("created".into(), json!(c.created.map(unix_ts_string)));
                d.insert("topic".into(), json!(c.topic));
                d.insert(
                    "topicRuns".into(),
                    runs_json(&runs_from_mirc(
                        &clip_mirc_codes(&c.topic, 200),
                        pal.text,
                        dark,
                        false,
                    )),
                );
                d.insert("userCount".into(), json!(c.users.len()));
                d.insert("usersGen".into(), json!(c.users_generation));
            }
        }
        Tab::Private(sid, did) => {
            if let Some(dm) = app.session(sid).and_then(|s| s.dm_by_id(did)) {
                d.insert("nick".into(), json!(dm.nick));
            }
        }
        Tab::ChannelList(sid) => {
            if let Some(s) = app.session(sid) {
                d.insert("listRev".into(), json!(s.channel_list_revision));
                d.insert("listCount".into(), json!(s.channel_list.len()));
                d.insert("listComplete".into(), json!(s.channel_list_complete));
                d.insert("filter".into(), json!(s.channel_filter));
                d.insert(
                    "sort".into(),
                    json!(match s.list_sort {
                        oxchat_core::model::ListSort::Name => "name",
                        oxchat_core::model::ListSort::Users => "users",
                        oxchat_core::model::ListSort::Topic => "topic",
                    }),
                );
                d.insert("asc".into(), json!(s.list_asc));
            }
        }
        Tab::DccChat(id) => {
            if let Some(i) = app.dcc.chat_index(id) {
                let c = &app.dcc.chats[i];
                d.insert("peer".into(), json!(c.peer));
                d.insert(
                    "chatState".into(),
                    json!(match c.state {
                        oxchat_core::dcc::DccChatState::Waiting => "waiting",
                        oxchat_core::dcc::DccChatState::Open => "open",
                        oxchat_core::dcc::DccChatState::Closed => "closed",
                    }),
                );
            }
        }
        Tab::XdccBrowser => {
            d.insert("packRev".into(), json!(app.xdcc.revision));
            d.insert("packCount".into(), json!(app.xdcc.packs.len()));
            d.insert(
                "networks".into(),
                json!(app
                    .xdcc
                    .networks()
                    .iter()
                    .map(|n| n.to_string())
                    .collect::<Vec<_>>()),
            );
        }
        Tab::Connect | Tab::Dcc => {}
    }
    let _ = now;
    Value::Object(d)
}

fn transfer_json(app: &IrcApp, t: &oxchat_core::dcc::DccTransfer) -> Value {
    let (status, error) = match &t.status {
        DccTransferStatus::Waiting => ("waiting", None),
        DccTransferStatus::Connecting => ("connecting", None),
        DccTransferStatus::Active => ("active", None),
        DccTransferStatus::Done => ("done", None),
        DccTransferStatus::Canceled => ("canceled", None),
        DccTransferStatus::Failed(e) => ("failed", Some(e.clone())),
    };
    json!({
        "id": t.id.get(), "peer": t.peer, "filename": t.filename, "path": t.path,
        "size": t.size, "received": t.received, "status": status, "error": error,
        "send": t.direction == DccDirection::Send,
        "rate": t.rate,
        "sizeText": oxchat_core::dcc::format_size(t.size),
        "rateText": oxchat_core::dcc::format_rate(t.rate),
        "etaText": oxchat_core::dcc::format_eta(t.size.saturating_sub(t.received), t.rate),
        "retryable": app.retry_request(t).is_some(),
    })
}

fn dcc_json(app: &IrcApp) -> Value {
    json!({
        "transfers": app.dcc.transfers.iter().map(|t| transfer_json(app, t)).collect::<Vec<_>>(),
        "offers": app.dcc.pending_offers.iter().map(|o| {
            let (kind, filename, size) = match &o.kind {
                DccOfferKind::Chat => ("chat", String::new(), 0),
                DccOfferKind::Send { filename, size } => ("send", filename.clone(), *size),
            };
            json!({
                "id": o.id.get(), "peer": o.peer, "kind": kind, "filename": filename, "size": size,
                "sizeText": oxchat_core::dcc::format_size(size),
                "address": match o.address() {
                    Some((ip, port)) => format!("{ip}:{port}"),
                    None => "passive".to_string(),
                },
                "local": o.targets_local_network(),
            })
        }).collect::<Vec<_>>(),
        "active": app.active_transfer_count(),
        "downloadDir": app.dcc.download_dir.display().to_string(),
    })
}

fn toasts_json(engine: &mut Engine, now: Instant) -> Value {
    let Engine {
        app, tls_toasts, ..
    } = engine;
    app.ui
        .notices
        .retain(|n| n.kind != NoticeKind::Info || now.duration_since(n.at) < NOTICE_LIFE);
    let mut out = Vec::new();
    for n in &app.ui.notices {
        let left = NOTICE_LIFE.saturating_sub(now.duration_since(n.at));
        let opacity = match n.kind {
            NoticeKind::Info => (left.as_secs_f32() / 0.4).min(1.0),
            NoticeKind::Error => 1.0,
        };
        out.push(json!({
            "k": "notice", "id": format!("n{}", n.id), "noticeId": n.id,
            "tone": if n.kind == NoticeKind::Error { "error" } else { "info" },
            "text": n.text, "opacity": opacity,
        }));
    }
    let several = app.sessions.len() > 1;
    let mut tls_live = Vec::new();
    for si in 0..app.sessions.len() {
        let name = app.session_label(si).to_string();
        let s = &app.sessions[si];
        let reconnecting = s.reconnect_pending || (s.connecting && s.reconnect_attempts > 0);
        if reconnecting {
            let attempt = s.reconnect_attempts.max(1);
            let text = match s.reconnect_at.filter(|_| s.reconnect_pending) {
                Some(at) => {
                    let left = (at + s.reconnect_delay).saturating_duration_since(now);
                    let secs = left.as_secs() + u64::from(left.subsec_nanos() > 0);
                    format!("Reconnecting to {name} — attempt {attempt} in {secs} s")
                }
                None => format!("Reconnecting to {name} — attempt {attempt}…"),
            };
            out.push(json!({
                "k": "reconnect", "id": format!("r{}", s.id.get()), "tone": "warning",
                "text": text, "session": s.id.get(), "waiting": s.reconnect_pending, "opacity": 1.0,
            }));
        }
        if let Some(alert) = &s.alert {
            let covered = (alert.kind == AlertKind::Connection && (reconnecting || s.connecting))
                // the assistant it would open is already on screen
                || (alert.kind == AlertKind::NickServ
                    && app.ui.nickserv_setup.as_ref().is_some_and(|n| n.session == s.id));
            if !covered {
                let text = if several {
                    format!("{name}: {}", alert.text)
                } else {
                    alert.text.clone()
                };
                let action = match alert.kind {
                    AlertKind::NickInUse => Some(("Change nick", "identity")),
                    AlertKind::Auth => Some(("Identity…", "identity")),
                    AlertKind::Connection if !s.connected => Some(("Reconnect", "reconnect")),
                    AlertKind::Connection => None,
                    AlertKind::NickServ => Some(("Set up NickServ", "nickserv")),
                };
                out.push(json!({
                    "k": "alert", "id": format!("a{}", s.id.get()), "tone": "error", "text": text,
                    "session": s.id.get(), "action": action.map(|a| a.1), "actionLabel": action.map(|a| a.0),
                    "opacity": 1.0,
                }));
            }
        }
        if s.connected && s.tls_unverified {
            tls_live.push(s.id);
            let sid = s.id;
            let at = *tls_toasts.entry(sid).or_insert(now);
            let left = NOTICE_LIFE.saturating_sub(now.duration_since(at));
            if !left.is_zero() {
                out.push(json!({
                    "k": "tls", "id": format!("t{}", sid.get()), "tone": "warning",
                    "text": format!("{name}: TLS certificate not verified"),
                    "opacity": (left.as_secs_f32() / 0.4).min(1.0),
                }));
            }
        }
    }
    tls_toasts.retain(|sid, _| tls_live.contains(sid));
    Value::Array(out)
}

/// Build the full snapshot (after the caller ran `tick`).
pub fn build(engine: &mut Engine) -> Value {
    let now = Instant::now();
    let v = variant(&engine.app, engine.system_dark);
    let pal = palette::palette(v);
    let toasts = toasts_json(engine, now);
    let app = &mut engine.app;

    let tints = session_tints(app, pal.dark);
    let sessions: Vec<Value> = (0..app.sessions.len())
        .map(|si| session_json(app, si, now, tints[si]))
        .collect();
    let active = app.ui.active;
    let detail = detail_json(app, &pal, now);

    // transcript revision of the active tab, so the frontend can tell
    // whether to refetch rows
    let (transcript_rev, transcript_dropped, unread_mark) = {
        let t = app.transcript_for(&active);
        (
            t.map(|t| t.total_ever()),
            t.map(|t| t.dropped()),
            app.ui
                .unread_mark
                .filter(|(tab, _)| *tab == active)
                .map(|(_, a)| a),
        )
    };

    let composer = {
        let budget = app
            .composer_budget()
            .map(|b| json!({"used": b.used, "limit": b.limit, "lines": b.lines}));
        json!({
            "budget": budget,
            "cmdMatches": app.ui.cmd_matches.iter().map(|c| json!({"name": c.name, "usage": c.usage, "help": c.help})).collect::<Vec<_>>(),
            "cmdIndex": app.ui.cmd_index,
            "focus": std::mem::take(&mut app.ui.focus_input),
            "prefill": Value::Null,
        })
    };

    let servers: Vec<Value> = app
        .servers
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut v = serde_json::to_value(s).unwrap_or(Value::Null);
            if let Some(o) = v.as_object_mut() {
                // secrets travel only inside `serverEdit`, while editing
                o.insert("password".into(), json!(""));
                o.insert("nickserv_password".into(), json!(""));
                o.insert("connected".into(), json!(app.saved_server_connected(i)));
                o.insert(
                    "label".into(),
                    json!(oxchat_core::app::helpers::saved_server_label(s)),
                );
            }
            v
        })
        .collect();

    let first_run = json!({
        "identityConfigured": app.identity_configured,
        "hasServers": !app.servers.is_empty(),
        "restore": app.restore_connections.len(),
        "anyConnected": app.sessions.iter().any(|s| s.connected),
    });

    let pending_redownload = app
        .ui
        .pending_redownload
        .as_ref()
        .map(|p| json!({"filename": p.filename, "bot": &*p.bot, "pack": p.pack}));
    let pending_xdcc_join = app.ui.pending_xdcc_join.as_ref().map(|p| {
        json!({
            "channel": &*p.channel,
            "network": &*p.network,
            "connected": app.xdcc_server_connected(p),
        })
    });
    let rejoin: Vec<Value> = app
        .sessions
        .iter()
        .filter(|s| s.rejoin_dialog_visible())
        .map(|s| json!({
            "session": s.id.get(),
            "label": s.name,
            "choices": s.rejoin_choices.iter().map(|(c, on)| json!({"name": c, "on": on})).collect::<Vec<_>>(),
        }))
        .collect();

    let nickserv_setup = app.ui.nickserv_setup.as_ref().map(|n| {
        let s = app.session(n.session);
        // what NickServ said since the last request, oldest first
        let replies: Vec<&String> = s
            .map(|s| {
                let fresh = s.nickserv_reply_count.saturating_sub(n.replies_from) as usize;
                s.nickserv_replies[s.nickserv_replies.len().saturating_sub(fresh)..]
                    .iter()
                    .collect()
            })
            .unwrap_or_default();
        json!({
            "session": n.session.get(),
            "opened": n.opened,
            "server": app.session_index(n.session).map(|si| app.session_label(si).to_string()).unwrap_or_default(),
            "connected": s.is_some_and(|s| s.registered),
            "channel": n.channel,
            "nick": n.nick,
            "account": n.account,
            "step": match n.step {
                NickServStep::Form => "form",
                NickServStep::Waiting => "waiting",
                NickServStep::Verify => "verify",
                NickServStep::Done => "done",
                NickServStep::Failed => "failed",
            },
            "register": n.register,
            "replies": replies,
            "saved": n.saved,
            "error": n.error,
        })
    });

    let edit = app
        .server_edit
        .as_ref()
        .map(|e| serde_json::to_value(e).unwrap_or(Value::Null));

    json!({
        "palette": palette_json(app, v),
        "prefs": prefs_json(app),
        "active": tab_json(&active),
        "appLevel": tab_is_app_level(&active),
        "sessions": sessions,
        "chatBase": {"nick": app.nick},
        "dcc": dcc_json(app),
        "dccOpen": app.ui.dcc_open,
        "xdccOpen": app.ui.xdcc_open,
        "detail": detail,
        "transcriptRev": transcript_rev,
        "transcriptDropped": transcript_dropped,
        "unreadMark": unread_mark,
        "composer": composer,
        "toasts": toasts,
        "nickservSetup": nickserv_setup,
        "servers": servers,
        "activeServer": app.active_server,
        "serverEdit": edit,
        "editingIndex": app.editing_index,
        "confirmRemoveServer": app.ui.confirm_remove_server,
        "confirmXdccPresets": app.ui.confirm_xdcc_presets,
        "quickConnectOpen": app.ui.quick_connect_open,
        // the global identity, password included, only while its dialog is open
        "identity": app.ui.identity_open.then(|| json!({
            "nick": app.nick, "username": app.username, "realname": app.realname,
            "password": app.password, "account": app.account,
        })),
        "modals": {
            "identity": app.ui.identity_open,
            "networks": app.ui.networks_open,
            "prefs": app.ui.prefs_open,
            "about": app.ui.show_about,
        },
        "firstRun": first_run,
        "pendingRedownload": pending_redownload,
        "pendingXdccJoin": pending_xdcc_join,
        "rejoin": rejoin,
        "attention": std::mem::take(&mut engine.attention),
        "repaintAfterMs": engine.repaint_after_ms,
        "version": oxchat_core::VERSION,
        "build": oxchat_core::BUILD,
        "status": app.status,
        "settingsSaveError": app.settings_save_error,
    })
}
