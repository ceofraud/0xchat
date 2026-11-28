//! Engine state the frontends display: nick and status colors, nick-list
//! order, unread counts and markers, and the scrollback cap.

use crate::app::helpers::session_status_color;
use crate::app::IrcApp;
use crate::format::{mirc_sort_users, nick_color};
use crate::model::{ChannelUser, DEFAULT_PREFIX_MODES, MAX_TRANSCRIPT_LINES};
use irc_proto::palette::{contrast, for_mode, palette, Variant};

#[test]
fn nick_color_is_stable_and_theme_dependent() {
    assert_eq!(nick_color("bob", true), nick_color("bob", true));
    assert_eq!(nick_color("Bob", false), nick_color("Bob", false));
    assert_ne!(nick_color("bob", true), nick_color("bob", false));
}

/// Raw `session_status_color` output must clear the 4.5:1 contrast floor
/// against every theme's bg once passed through `for_mode` — the WARNING
/// case (connecting/unregistered) reads at ~1.9:1 on Light otherwise. The
/// idle "not connected" gray is exempt, like `Palette::text_faint`.
#[test]
fn session_status_color_clears_contrast_floor_once_mode_mapped() {
    let mut app = IrcApp::for_test();
    let s = &mut app.sessions[0];

    // Set explicitly each time so no case depends on a previous one's flags.
    let cases: &[(&str, &str, bool, bool)] = &[
        ("connecting", "Connected — registering…", true, false),
        ("registered", "Connected", true, true),
        ("errored", "Error: connect failed", false, false),
    ];

    for (label, status, connected, registered) in cases {
        s.status = (*status).into();
        s.connected = *connected;
        s.registered = *registered;
        let raw = session_status_color(s);
        for v in [Variant::Light, Variant::Dark, Variant::Darcula] {
            let painted = for_mode(v, raw);
            let bg = palette(v).bg;
            let c = contrast(painted, bg);
            assert!(
                c >= 4.5,
                "{label} on {v:?}: status color/bg contrast too low: {c} \
                 (raw {raw:?} was not routed through for_mode correctly)"
            );
        }
    }

    // Exempt from the floor, but for_mode still must not retint it.
    s.status = "Not connected".into();
    s.connected = false;
    s.registered = false;
    let gray = session_status_color(s);
    for v in [Variant::Light, Variant::Dark, Variant::Darcula] {
        assert_eq!(
            for_mode(v, gray),
            gray,
            "{v:?}: idle gray must pass through for_mode unchanged"
        );
    }
}

#[test]
fn mirc_sort_users_groups_by_status_mode() {
    let users = vec![
        ChannelUser {
            modes: vec![],
            nick: "alice".into(),
            ..Default::default()
        },
        ChannelUser {
            modes: vec!['v'],
            nick: "carol".into(),
            ..Default::default()
        },
        ChannelUser {
            modes: vec!['o'],
            nick: "bob".into(),
            ..Default::default()
        },
        ChannelUser {
            modes: vec![],
            nick: "Dave".into(),
            ..Default::default()
        },
        ChannelUser {
            modes: vec!['v'],
            nick: "eve".into(),
            ..Default::default()
        },
    ];
    let sorted = mirc_sort_users(&users, DEFAULT_PREFIX_MODES);
    let nicks: Vec<&str> = sorted.iter().map(|u| u.nick.as_str()).collect();
    assert_eq!(nicks, vec!["bob", "carol", "eve", "alice", "Dave"]);
}

#[test]
fn mirc_sort_users_respects_prefix_table_order() {
    let users = vec![
        ChannelUser {
            modes: vec!['o'],
            nick: "op".into(),
            ..Default::default()
        },
        ChannelUser {
            modes: vec!['q'],
            nick: "owner".into(),
            ..Default::default()
        },
    ];
    let sorted = mirc_sort_users(&users, DEFAULT_PREFIX_MODES);
    assert_eq!(sorted[0].nick, "owner");
    assert_eq!(sorted[1].nick, "op");
}

#[test]
fn unread_counts_follow_lines_and_activation() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.ui.active = app.session_tab(0);

    assert_eq!(app.unread_for(&app.session_tab(0)), 0);
    app.sessions[0].log.push_line("*** hello".into());
    app.sessions[0].log.push_line("*** world".into());
    assert_eq!(app.unread_for(&app.session_tab(0)), 2);
    app.activate_tab(app.session_tab(0));
    assert_eq!(app.unread_for(&app.session_tab(0)), 0);

    app.ensure_channel("#test", "tester");
    assert!(app.ui.active == app.channel_tab(0, 0));
    app.sessions[0].push_channel_line("#test", "<bob> hi".into());
    // update() marks the active tab read every frame, so it stays at zero.
    app.mark_read(&app.channel_tab(0, 0));
    assert_eq!(app.unread_for(&app.channel_tab(0, 0)), 0);
    app.activate_tab(app.session_tab(0));
    app.sessions[0].push_channel_line("#test", "<carol> you around?".into());
    assert_eq!(app.unread_for(&app.channel_tab(0, 0)), 1);
    app.activate_tab(app.channel_tab(0, 0));
    assert_eq!(app.unread_for(&app.channel_tab(0, 0)), 0);
}

#[test]
fn closing_a_tab_drops_its_read_marker() {
    // The read marker lives on the `Channel` itself (`ReadCursor`), so
    // closing a tab drops it automatically — no parallel vec to go stale.
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.ensure_channel("#a", "tester");
    app.ensure_channel("#b", "tester");
    assert_eq!(app.sessions[0].channels.len(), 2);
    app.close_tab(app.channel_tab(0, 0));
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#b");
}

#[test]
fn scrollback_cap_drops_oldest_lines_and_keeps_unread_count_stable() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.ensure_channel("#test", "tester");
    app.mark_read(&app.channel_tab(0, 0));
    app.activate_tab(app.session_tab(0));

    // Push past the cap while inactive so every line counts as unread; the
    // read cursor must shift back with the dropped lines so the unread
    // count doesn't change just because old history fell off the front.
    for i in 0..MAX_TRANSCRIPT_LINES + 10 {
        app.sessions[0].push_channel_line("#test", format!("line {i}"));
    }
    let ch = &app.sessions[0].channels[0];
    assert_eq!(ch.transcript.len(), MAX_TRANSCRIPT_LINES);
    assert_eq!(ch.transcript.first().unwrap().text(), "line 10");
    assert_eq!(app.unread_for(&app.channel_tab(0, 0)), MAX_TRANSCRIPT_LINES);
}

/// The "New messages" divider (`UiState::unread_mark`) must latch BEFORE
/// either read-marking path (`activate_tab`'s synchronous mark, and
/// `tick`'s per-frame re-mark) runs — latching after either sees "fully
/// read" and captures nothing, so the divider silently never appears.
#[test]
fn unread_mark_latches_on_activation_and_survives_further_ticks() {
    let mut app = IrcApp::for_test();
    // `Tab::Channel` is valid only for a connected session (`active_tab_valid`),
    // otherwise `tick` would bounce `active` back to `Tab::Connect` — a real
    // but separate behavior this test doesn't mean to exercise.
    app.sessions[0].connected = true;
    app.ensure_channel("#test", "tester");
    // `ensure_channel` leaves `active` on the new channel — back out so
    // `activate_tab` below is a real transition, not a no-op.
    app.ui.active = app.session_tab(0);
    app.tick();

    app.sessions[0].push_channel_line("#test", "<bob> one".into());
    app.sessions[0].push_channel_line("#test", "<carol> two".into());
    assert_eq!(app.unread_for(&app.channel_tab(0, 0)), 2);

    app.activate_tab(app.channel_tab(0, 0));
    // Click path alone, no tick yet.
    assert_eq!(
        app.unread_for(&app.channel_tab(0, 0)),
        0,
        "activation marks read"
    );
    let (marked_tab, abs) = app.ui.unread_mark.expect("a boundary was latched");
    assert!(marked_tab == app.channel_tab(0, 0));
    assert_eq!(abs, 0, "boundary sits before the two now-read messages");

    // Must not move the boundary, even though mark_read runs every tick.
    app.tick();
    app.tick();
    let (_, abs_again) = app.ui.unread_mark.unwrap();
    assert_eq!(
        abs_again, abs,
        "must not re-latch while the tab stays active"
    );

    app.activate_tab(app.session_tab(0));
    app.sessions[0].push_channel_line("#test", "<dave> while you were out".into());
    app.activate_tab(app.channel_tab(0, 0));
    let (marked_tab, abs) = app.ui.unread_mark.unwrap();
    assert!(marked_tab == app.channel_tab(0, 0));
    assert_eq!(abs, 2, "boundary now sits before the third message");
}

/// `ReadCursor::total_ever` must keep climbing even once the scrollback cap
/// truncates `lines` — a future windowed-access API needs a revision number
/// that never goes backward, unlike `lines.len()`, which saturates.
#[test]
fn transcript_revision_stays_monotonic_across_scrollback_truncation() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.ensure_channel("#test", "tester");

    for i in 0..MAX_TRANSCRIPT_LINES + 1000 {
        app.sessions[0].push_channel_line("#test", format!("line {i}"));
    }
    let ch = &app.sessions[0].channels[0];
    let total = MAX_TRANSCRIPT_LINES as u64 + 1000;
    assert_eq!(ch.transcript.len(), MAX_TRANSCRIPT_LINES);
    assert_eq!(ch.transcript.total_ever(), total);
    assert_eq!(ch.transcript.dropped(), total - MAX_TRANSCRIPT_LINES as u64);
    assert_eq!(app.unread_for(&app.channel_tab(0, 0)), MAX_TRANSCRIPT_LINES);
}
