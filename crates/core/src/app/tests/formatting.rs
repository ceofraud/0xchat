//! mIRC formatting codes, long-message splitting and CTCP ACTION.

use crate::app::IrcApp;
use crate::format::{
    parse_connect_delay_reason, parse_ctcp, parse_mirc_codes, parse_umodes, split_list_topic,
    split_long_message, strip_mirc_codes, usermodes_display, MircSeg,
};
use crate::model::{WhoisInfo, DEFAULT_PREFIX_MODES};

fn seg(text: &str, bold: bool, color: Option<u8>) -> MircSeg {
    MircSeg {
        text: text.into(),
        bold,
        italic: false,
        underline: false,
        color,
        bg: None,
    }
}

#[test]
fn mirc_bold_codes_wrap_plain_text() {
    // The exact shape from #moviegods pack announcements.
    assert_eq!(
        parse_mirc_codes("\u{2}#168\u{2}   9x [5.5G] file.mkv"),
        vec![
            seg("#168", true, None),
            seg("   9x [5.5G] file.mkv", false, None),
        ]
    );
}

#[test]
fn hex_color_monospace_and_strikethrough_codes_are_not_text() {
    assert_eq!(strip_mirc_codes("\u{4}FF0000red\u{4} plain"), "red plain");
    assert_eq!(strip_mirc_codes("\u{4}ff0000,00FF00x"), "x");
    // fewer than six hex digits: a bare reset, the text stays
    assert_eq!(strip_mirc_codes("\u{4}ABCgood"), "ABCgood");
    // a comma not followed by six hex digits is ordinary text
    assert_eq!(strip_mirc_codes("\u{4}FF0000, then"), ", then");
    assert_eq!(
        strip_mirc_codes("\u{11}mono\u{11} \u{1e}strike\u{1e}"),
        "mono strike"
    );
    let text: String = parse_mirc_codes("\u{4}FF0000a\u{11}b\u{1e}c")
        .into_iter()
        .map(|seg| seg.text)
        .collect();
    assert_eq!(text, "abc");
    assert_eq!(
        crate::format::clip_mirc_codes("\u{4}FF0000abcdef", 3),
        "\u{4}FF0000ab\u{f}…"
    );
}

#[test]
fn mirc_bold_is_a_toggle() {
    assert_eq!(
        parse_mirc_codes("a\u{2}b\u{2}c"),
        vec![
            seg("a", false, None),
            seg("b", true, None),
            seg("c", false, None)
        ]
    );
}

#[test]
fn mirc_color_with_foreground_only() {
    assert_eq!(
        parse_mirc_codes("\u{3}4red text"),
        vec![seg("red text", false, Some(4))]
    );
}

#[test]
fn mirc_color_with_background_and_two_digits() {
    let segs = parse_mirc_codes("\u{3}12,5x");
    assert_eq!(segs.len(), 1);
    assert_eq!(segs[0].color, Some(12));
    assert_eq!(segs[0].bg, Some(5));
    assert_eq!(segs[0].text, "x");
}
#[test]
fn mirc_background_persists_across_foreground_changes() {
    // mIRC keeps the background until changed or reset — Rizon's
    // `\x034,1 … \x037 … \x035 …` decorative topics rely on this.
    let segs = parse_mirc_codes("\u{3}3,5a\u{3}8b\u{3}c");
    assert_eq!(segs.len(), 3);
    assert_eq!(segs[0].color, Some(3));
    assert_eq!(segs[0].bg, Some(5));
    assert_eq!(segs[1].color, Some(8));
    assert_eq!(
        segs[1].bg,
        Some(5),
        "background must persist across a fg-only \x03N"
    );
    // A bare \x03 resets both.
    assert_eq!(segs[2].color, None);
    assert_eq!(segs[2].bg, None);
}

#[test]
fn mirc_color_99_renders_as_default_color() {
    // mIRC color 99 = default text/background → no color run.
    let segs = parse_mirc_codes("\u{3}99default \u{3}4,99red-on-default");
    assert_eq!(segs[0].color, None);
    assert_eq!(segs[0].bg, None);
    assert_eq!(segs[1].color, Some(4));
    assert_eq!(segs[1].bg, None, "bg 99 means no background");
}

#[test]
fn mirc_color_reset_and_reset_all() {
    // Bare \x03 with no digits resets the color; \x0f resets everything.
    let segs = parse_mirc_codes("\u{3}4red\u{3}plain\u{2}b\u{0f}end");
    assert_eq!(
        segs,
        vec![
            seg("red", false, Some(4)),
            seg("plain", false, None),
            seg("b", true, None),
            seg("end", false, None),
        ]
    );
}

#[test]
fn mirc_reverse_swaps_fg_and_bg() {
    let segs = parse_mirc_codes("\u{3}12,5A\u{16}B");
    assert_eq!(segs.len(), 2);
    assert_eq!(segs[0].color, Some(12));
    assert_eq!(segs[0].bg, Some(5));
    assert_eq!(segs[1].color, Some(5)); // swapped
    assert_eq!(segs[1].bg, Some(12));
}

#[test]
fn mirc_italic_and_underline_flags() {
    let segs = parse_mirc_codes("u\u{1f}nder\u{1f} i\u{1d}tal\u{1d}");
    assert!(segs[1].underline);
    assert_eq!(segs[1].text, "nder");
    assert!(segs[3].italic);
    assert_eq!(segs[3].text, "tal");
}

#[test]
fn strip_removes_codes_keeps_text() {
    assert_eq!(
        strip_mirc_codes("\u{2}#168\u{2}  \u{3}4green\u{0f} x"),
        "#168  green x"
    );
    assert_eq!(strip_mirc_codes("\u{3}12,5x"), "x");
    assert_eq!(strip_mirc_codes("plain"), "plain");
    assert_eq!(strip_mirc_codes("\u{3}"), "");
    assert_eq!(strip_mirc_codes("a\u{3}b"), "ab"); // bare \x03 dropped
}

#[test]
fn mirc_color_keeps_a_comma_that_is_not_a_background() {
    assert_eq!(strip_mirc_codes("\u{3}04red\u{3}, blue"), "red, blue");
    assert_eq!(strip_mirc_codes("\u{3}4,hi"), ",hi");
    assert_eq!(strip_mirc_codes("\u{3},5x"), ",5x");
    let segs = parse_mirc_codes("\u{3}4,hi");
    assert_eq!(segs, vec![seg(",hi", false, Some(4))]);
    // a real background is still consumed
    assert_eq!(strip_mirc_codes("\u{3}4,5x"), "x");
    assert_eq!(clip_mirc_codes_len("\u{3}4,hi there", 3), ",h…");
}

fn clip_mirc_codes_len(s: &str, max: usize) -> String {
    strip_mirc_codes(&crate::format::clip_mirc_codes(s, max))
}

#[test]
fn long_message_splits_at_word_boundaries() {
    let line = format!("PRIVMSG #chan :{}", "word ".repeat(100));
    let chunks = split_long_message(&line, 510);
    assert!(chunks.len() > 1);
    for c in &chunks {
        assert!(c.len() <= 510, "chunk is {} bytes", c.len());
        // A hard-cut fallback chunk could also lack a trailing boundary
        // space, so just assert nothing exceeds the limit and none is empty.
        assert!(!c.is_empty());
    }
    assert!(chunks.iter().all(|c| c.len() <= 510));
    // Splits only ever drop the boundary space, so rejoining recovers the text.
    let joined: String = chunks.join(" ");
    assert_eq!(joined, line);
}

#[test]
fn unbroken_text_falls_back_to_hard_cut() {
    let line = format!("PRIVMSG #chan :{}", "a".repeat(800));
    let chunks = split_long_message(&line, 510);
    assert!(chunks.len() > 1);
    for c in &chunks {
        assert!(c.len() <= 510);
        assert!(!c.is_empty());
    }
    // Header (15 chars) + all 800 'a's, minus the boundary space after
    // "#chan" that the word-boundary split drops.
    let total: usize = chunks.iter().map(|c| c.len()).sum();
    assert_eq!(total, 15 + 800 - 1);
}

#[test]
fn short_line_is_unchanged_by_split() {
    let line = "PRIVMSG #chan :hi".to_string();
    let chunks = split_long_message(&line, 510);
    assert_eq!(chunks, vec![line]);
}

fn sent_lines(cmd_rx: &std::sync::mpsc::Receiver<crate::conn::Command>) -> Vec<String> {
    cmd_rx
        .try_iter()
        .map(|c| match c {
            crate::conn::Command::Send(raw) => raw,
            other => panic!("expected Send, got {other:?}"),
        })
        .collect()
}

#[test]
fn send_line_splits_and_logs_warning() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    let long_body = "b".repeat(600);
    app.send_line(format!("PRIVMSG #chan :{long_body}"));
    let sent = sent_lines(&cmd_rx);
    assert!(sent.len() > 1, "expected multiple lines, got {sent:?}");
    let mut body = String::new();
    for raw in &sent {
        // Room for the relay prefix the server adds on the receiving side.
        assert!(raw.len() <= 412, "line is {} bytes", raw.len());
        assert!(raw.ends_with("\r\n"));
        // Every chunk is a complete message — never a bare continuation
        // the server would parse as a command of its own.
        let text = raw
            .trim_end_matches("\r\n")
            .strip_prefix("PRIVMSG #chan :")
            .unwrap_or_else(|| panic!("chunk lost its header: {raw:?}"));
        body.push_str(text);
    }
    assert_eq!(body, long_body, "nothing dropped or duplicated");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("split into")));
}

#[test]
fn long_prose_never_leaks_a_word_as_a_command() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    let prose = "quit smoking because it is bad for you ".repeat(30);
    app.send_line(format!("PRIVMSG #chan :{}", prose.trim_end()));
    let sent = sent_lines(&cmd_rx);
    assert!(sent.len() > 1);
    assert!(
        sent.iter().all(|l| l.starts_with("PRIVMSG #chan :")),
        "{sent:?}"
    );
}

#[test]
fn long_action_is_reframed_per_chunk() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    let text = "waves ".repeat(150);
    app.send_line(format!(
        "PRIVMSG #chan :\u{1}ACTION {}\u{1}",
        text.trim_end()
    ));
    let sent = sent_lines(&cmd_rx);
    assert!(sent.len() > 1);
    for raw in &sent {
        assert!(raw.starts_with("PRIVMSG #chan :\u{1}ACTION "), "{raw:?}");
        assert!(raw.ends_with("\u{1}\r\n"), "{raw:?}");
    }
}

#[test]
fn send_line_never_puts_a_second_command_on_the_wire() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.send_line("PRIVMSG #chan :hi\r\nQUIT :bye".into());
    assert_eq!(
        sent_lines(&cmd_rx),
        vec!["PRIVMSG #chan :hi\r\n".to_string()]
    );
}

#[test]
fn overlong_non_message_line_is_truncated_not_split() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.send_line(format!("TOPIC #chan :{}", "t".repeat(600)));
    let sent = sent_lines(&cmd_rx);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].len(), 512);
    assert!(sent[0].starts_with("TOPIC #chan :"));
}

#[test]
fn pasted_lines_are_sent_as_separate_messages() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    app.ui.active = app.channel_tab(0, 0);
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.ui.input = "hi\r\nQUIT :bye\n\nthird".into();
    app.handle_input();
    assert_eq!(
        sent_lines(&cmd_rx),
        vec![
            "PRIVMSG #test :hi\r\n".to_string(),
            "PRIVMSG #test :QUIT :bye\r\n".to_string(),
            "PRIVMSG #test :third\r\n".to_string(),
        ]
    );
    assert!(app.ui.input.is_empty());
}

#[test]
fn reconnect_backoff_doubles_and_caps() {
    let mut app = IrcApp::for_test();
    app.sessions[0].auto_reconnect = true;
    app.schedule_reconnect();
    assert_eq!(app.sessions[0].reconnect_delay.as_secs(), 2);
    app.schedule_reconnect();
    assert_eq!(app.sessions[0].reconnect_delay.as_secs(), 4);
    app.sessions[0].reconnect_attempts = 10; // far past the cap
    app.schedule_reconnect();
    assert_eq!(app.sessions[0].reconnect_delay.as_secs(), 30);
    assert!(app.sessions[0].reconnect_pending);
    assert!(app.sessions[0].status.contains("reconnecting in 30s"));
}

#[test]
fn topic_change_broadcast_updates_topic() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":op!o@h TOPIC #test :new topic here\r\n");
    assert_eq!(app.sessions[0].channels[0].topic, "new topic here");
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("op sets the topic: new topic here")));
}

#[test]
fn no_topic_331_clears_topic() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 332 tester #test :old topic\r\n");
    assert_eq!(app.sessions[0].channels[0].topic, "old topic");
    // 331 (RPL_NOTOPIC) clears it.
    app.route_line(":server 331 tester #test :No topic is set\r\n");
    assert!(app.sessions[0].channels[0].topic.is_empty());
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("No topic is set")));
}

#[test]
fn list_reply_322_builds_entries_and_opens_browser() {
    let mut app = IrcApp::for_test();
    // 321 starts a fresh listing, 322 appends, 323 completes it.
    app.route_line(":server 321 tester Channel :Users Name\r\n");
    app.route_line(":server 322 tester #rust 42 :Rust programming\r\n");
    app.route_line(":server 322 tester #games 7 :Gaming\r\n");
    assert_eq!(app.sessions[0].channel_list.len(), 2);
    assert_eq!(app.sessions[0].channel_list[0].name, "#rust");
    assert_eq!(app.sessions[0].channel_list[0].users, 42);
    assert_eq!(app.sessions[0].channel_list[0].topic, "Rust programming");
    assert_eq!(app.sessions[0].channel_list[1].name, "#games");
    assert_eq!(app.sessions[0].channel_list[1].users, 7);
    // The browser only opens when a listing was requested (/list first).
    app.sessions[0].channel_list_open = true;
    // LISTEND switches to the channel browser tab.
    app.route_line(":server 323 tester :End of /LIST\r\n");
    assert!(app.ui.active == app.channel_list_tab(0));
}

#[test]
fn a_listing_is_complete_only_once_323_arrives() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 321 tester Channel :Users Name\r\n");
    assert!(!app.sessions[0].channel_list_complete);
    app.route_line(":server 322 tester #rust 42 :Rust programming\r\n");
    app.route_line(":server 322 tester #games 7 :Gaming\r\n");
    assert!(!app.sessions[0].channel_list_complete);
    app.route_line(":server 323 tester :End of /LIST\r\n");
    assert!(app.sessions[0].channel_list_complete);
    // the next listing starts over
    app.route_line(":server 321 tester Channel :Users Name\r\n");
    assert!(!app.sessions[0].channel_list_complete);
}

#[test]
fn list_reply_322_splits_mode_block_from_topic() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 321 tester Channel :Users Name\r\n");
    // hybrid-style: the channel modes are prepended to the topic.
    app.route_line(":server 322 tester #movie 12 :[+nt] XDCC packs\r\n");
    // No mode block: the topic is stored verbatim, modes empty.
    app.route_line(":server 322 tester #plain 3 :no modes here\r\n");
    assert_eq!(app.sessions[0].channel_list.len(), 2);
    assert_eq!(app.sessions[0].channel_list[0].modes, "+nt");
    assert_eq!(app.sessions[0].channel_list[0].topic, "XDCC packs");
    assert_eq!(app.sessions[0].channel_list[1].modes, "");
    assert_eq!(app.sessions[0].channel_list[1].topic, "no modes here");
}

#[test]
fn split_list_topic_peels_only_real_mode_blocks() {
    // The user's case: hybrid-style LIST topics carry the channel modes.
    assert_eq!(
        split_list_topic("[+nt] topic lala"),
        (Some("+nt".to_string()), "topic lala".to_string())
    );
    // No bracket block: topic untouched.
    assert_eq!(
        split_list_topic("plain topic"),
        (None, "plain topic".to_string())
    );
    // Merely starting with brackets is NOT a mode block — real ones carry a +/- sign.
    assert_eq!(
        split_list_topic("[OT] discussion"),
        (None, "[OT] discussion".to_string())
    );
    // bahamut-style: modes plus a creation timestamp after a space.
    assert_eq!(
        split_list_topic("[+nt 1234567890] created"),
        (Some("+nt 1234567890".to_string()), "created".to_string())
    );
    // Empty brackets are not a mode block (no sign).
    assert_eq!(split_list_topic("[] empty"), (None, "[] empty".to_string()));
    // No space after the block is required.
    assert_eq!(
        split_list_topic("[+s]hi"),
        (Some("+s".to_string()), "hi".to_string())
    );
    // Multi-byte first char: byte index 1 is INSIDE the char, which panics
    // if sliced there (crash regression on a real LIST reply).
    assert_eq!(
        split_list_topic("增字] whatever"),
        (None, "增字] whatever".to_string())
    );
    // Multi-byte chars inside the brackets are not mode letters.
    assert_eq!(
        split_list_topic("[增] topic"),
        (None, "[增] topic".to_string())
    );
}

#[test]
fn list_end_without_request_does_not_open_browser() {
    let mut app = IrcApp::for_test();
    // A stale/unsolicited LIST reply must not yank the user into the browser tab.
    app.route_line(":server 322 tester #rust 42 :Rust programming\r\n");
    app.route_line(":server 323 tester :End of /LIST\r\n");
    assert_eq!(app.sessions[0].channel_list.len(), 1); // entries still recorded
    assert!(app.ui.active != app.channel_list_tab(0));
}

#[test]
fn channel_list_tab_hidden_until_list_requested() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    // Connected, but no /list yet: no Channel list entry anywhere.
    assert!(!app
        .tab_entries()
        .iter()
        .any(|(t, _)| *t == app.channel_list_tab(0)));
    // The Tools-menu path opens it (send_line is a no-op without a conn).
    app.open_channel_list();
    assert!(app.sessions[0].channel_list_open);
    assert!(app
        .tab_entries()
        .iter()
        .any(|(t, _)| *t == app.channel_list_tab(0)));
    // Closing it hides it again until the next /list.
    app.close_tab(app.channel_list_tab(0));
    assert!(!app.sessions[0].channel_list_open);
    assert!(!app
        .tab_entries()
        .iter()
        .any(|(t, _)| *t == app.channel_list_tab(0)));
}

#[test]
fn list_start_resets_previous_entries() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 322 tester #old 1 :old\r\n");
    assert_eq!(app.sessions[0].channel_list.len(), 1);
    // A new LIST request wipes the old data before new entries arrive.
    app.route_line(":server 321 tester Channel :Users Name\r\n");
    assert!(app.sessions[0].channel_list.is_empty());
}

#[test]
fn join_channel_sends_join_and_opens_tab() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.join_channel("#newchan");
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#newchan");
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "JOIN #newchan\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn slash_quit_sends_its_reason() {
    use crate::conn::Command;
    let quit = |input: &str| {
        let mut app = IrcApp::for_test();
        let cmd_rx = crate::app::tests::wire_conn(&mut app);
        app.ui.input = input.into();
        app.handle_input();
        cmd_rx
            .try_iter()
            .find_map(|c| match c {
                Command::Quit(reason) => Some(reason),
                Command::Send(_) => None,
            })
            .expect("no QUIT")
    };
    assert_eq!(quit("/quit going home").as_deref(), Some("going home"));
    assert_eq!(quit("/QUIT  spaced  ").as_deref(), Some("spaced"));
    // no reason: the connection thread's default
    assert_eq!(quit("/quit"), None);
}

#[test]
fn slash_list_opens_browser_and_sends_list() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.ui.input = "/list".into();
    app.handle_input();
    assert!(app.ui.active == app.channel_list_tab(0));
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "LIST\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn parse_connect_delay_reason_matches_scenep2p_message() {
    assert_eq!(
        parse_connect_delay_reason(
            "You must be connected for at least 60 seconds before you can use this command"
        ),
        Some(60)
    );
    assert_eq!(parse_connect_delay_reason("Unknown command"), None);
    assert_eq!(parse_connect_delay_reason("hey how's it going"), None);
    // The phrase, but followed by something that isn't a seconds count.
    assert_eq!(
        parse_connect_delay_reason("You must be connected for at least 3 of the checks"),
        None
    );
}

/// A 421 whose trailing param carries a real reason must show that reason,
/// not generic "Unknown command" boilerplate — otherwise SceneP2P's "wait 60
/// seconds" message looks like an unsupported command.
#[test]
fn unknown_command_421_keeps_the_servers_own_reason() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":Neutrino.SceneP2P.net 421 tester LIST :You must be connected for at least 60 seconds before you can use this command\r\n",
    );
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("LIST: You must be connected for at least 60 seconds")));
    assert!(
        !app.sessions[0]
            .log
            .iter_text()
            .any(|l| l.contains("Unknown command")),
        "must not report a rate-limited command as unknown"
    );
}

#[test]
fn absurd_list_connect_delay_is_capped_not_a_panic() {
    let mut app = IrcApp::for_test();
    app.sessions[0].current_nick = "tester".into();
    app.sessions[0].channel_list_open = true;
    app.route_line(
        ":srv 421 tester LIST :You must be connected for at least 18446744073709551615 seconds\r\n",
    );
    let at = app.sessions[0].list_retry_at.expect("retry armed");
    assert!(at <= std::time::Instant::now() + std::time::Duration::from_secs(601));
}

#[test]
fn list_connect_delay_421_arms_automatic_retry_and_resends_on_tick() {
    let mut app = IrcApp::for_test();
    app.sessions[0].current_nick = "tester".into();
    app.sessions[0].connected = true;
    let cmd_rx = crate::app::tests::wire_conn(&mut app);

    // The retry only arms for a listing the user actually asked for.
    app.sessions[0].channel_list_open = true;
    app.route_line(
        ":Neutrino.SceneP2P.net 421 tester LIST :You must be connected for at least 60 seconds before you can use this command\r\n",
    );
    assert!(app.sessions[0].list_retry_at.is_some());
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("LIST needs 60s connected first")));

    // Force the deadline into the past so `tick` fires the retry immediately.
    app.sessions[0].list_retry_at =
        Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
    app.tick();

    assert!(app.sessions[0].list_retry_at.is_none());
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "LIST\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn server_error_sets_status_and_prominent_line() {
    let mut app = IrcApp::for_test();
    app.sessions[0].connected = true;
    app.route_line(":irc.example ERROR :Closing Link: flood\r\n");
    // The "Error:" prefix turns the status bar red.
    assert!(app.sessions[0].status.starts_with("Error:"));
    assert!(app.sessions[0].status.contains("Closing Link"));
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("*** ERROR:")));
}

#[test]
fn invite_is_recorded_and_logged() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h INVITE tester :#secret\r\n");
    assert_eq!(app.sessions[0].pending_invites.len(), 1);
    assert_eq!(app.sessions[0].pending_invites[0].from, "bob");
    assert_eq!(app.sessions[0].pending_invites[0].channel, "#secret");
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("bob invites you to #secret")));
}

#[test]
fn accepting_invite_joins_channel() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.route_line(":bob!b@h INVITE tester :#secret\r\n");
    // Simulate the "Join" button: join the invited channel, drop the invite.
    let channel = app.sessions[0].pending_invites[0].channel.clone();
    app.join_channel(&channel);
    app.sessions[0].pending_invites.clear();
    assert_eq!(app.sessions[0].channels.len(), 1);
    assert_eq!(app.sessions[0].channels[0].name, "#secret");
    assert!(app.sessions[0].pending_invites.is_empty());
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "JOIN #secret\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn short_line_is_untouched() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.send_line("PRIVMSG #chan :hi".into());
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "PRIVMSG #chan :hi\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
    // No truncation warning for a short line.
    assert!(!app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("truncated")));
}

#[test]
fn umode_reply_221_sets_user_modes() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 221 tester :+i\r\n");
    assert_eq!(app.sessions[0].usermodes, vec!['i']);
    // A combined modes string.
    app.route_line(":server 221 tester :+iw\r\n");
    assert_eq!(app.sessions[0].usermodes, vec!['i', 'w']);
}

#[test]
fn usermodes_display_and_parse_umodes_handle_signs_and_dedup() {
    assert_eq!(usermodes_display(&[]), "+");
    assert_eq!(usermodes_display(&['i', 'w']), "+iw");
    // parse_umodes applies '+'/'-' in order, sorts, and dedupes.
    assert_eq!(parse_umodes("+i-w"), vec!['i']);
    assert_eq!(parse_umodes("-i+w"), vec!['w']);
    assert_eq!(parse_umodes("+iiw"), vec!['i', 'w']);
}

#[test]
fn mode_on_self_applies_usermode_change() {
    let mut app = IrcApp::for_test();
    // Server echo of `MODE tester +i` — target is our nick, not a channel.
    app.route_line(":tester!t@h MODE tester :+i\r\n");
    assert_eq!(app.sessions[0].usermodes, vec!['i']);
    // Add another, then remove one.
    app.route_line(":tester!t@h MODE tester :+w\r\n");
    assert_eq!(app.sessions[0].usermodes, vec!['i', 'w']);
    app.route_line(":tester!t@h MODE tester :-i\r\n");
    assert_eq!(app.sessions[0].usermodes, vec!['w']);
    // A combined string in one message.
    app.route_line(":tester!t@h MODE tester :+i-w\r\n");
    assert_eq!(app.sessions[0].usermodes, vec!['i']);
}

#[test]
fn channel_mode_on_channel_is_not_treated_as_usermode() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":server 353 tester = #test :@bob\r\n");
    // A channel MODE (target is a channel) must not touch user modes.
    app.route_line(":op!o@h MODE #test +o bob\r\n");
    assert!(app.sessions[0].usermodes.is_empty());
    assert_eq!(
        app.sessions[0].channels[0]
            .users
            .by_name("bob")
            .unwrap()
            .display_with(DEFAULT_PREFIX_MODES),
        "@bob"
    );
}

#[test]
fn whois_block_accumulates_and_completes() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 311 tester bob bobby irc.example.net * :Bob Example\r\n");
    app.route_line(":server 312 tester bob irc.example.net :Example IRC\r\n");
    app.route_line(":server 319 tester bob :@#rust +#linux\r\n");
    app.route_line(":server 317 tester bob 120 1710000000\r\n");
    app.route_line(":server 313 tester bob :is an IRC operator\r\n");
    // Before ENDOFWHOIS, the block is still in progress (not finalized).
    assert!(app.sessions[0].last_whois.is_none());
    app.route_line(":server 318 tester bob :End of /WHOIS list\r\n");
    let w = app.sessions[0]
        .last_whois
        .as_ref()
        .expect("whois finalized");
    assert_eq!(w.nick, "bob");
    assert_eq!(w.user, "bobby");
    assert_eq!(w.host, "irc.example.net");
    assert_eq!(w.realname, "Bob Example");
    assert_eq!(w.server, "irc.example.net");
    assert_eq!(w.server_info, "Example IRC");
    assert_eq!(w.channels, "@#rust +#linux");
    assert_eq!(w.idle_secs, Some(120));
    assert!(w.operator);
}

#[test]
fn whois_away_is_attached_to_block() {
    let mut app = IrcApp::for_test();
    app.route_line(":server 311 tester bob bobby h * :Bob\r\n");
    app.route_line(":server 301 tester bob :gone fishing\r\n");
    app.route_line(":server 318 tester bob :End of /WHOIS list\r\n");
    let w = app.sessions[0]
        .last_whois
        .as_ref()
        .expect("whois finalized");
    assert_eq!(w.away.as_deref(), Some("gone fishing"));
}

#[test]
fn who_reply_352_builds_rows() {
    let mut app = IrcApp::for_test();
    app.route_line(
        ":server 352 tester #rust bobby irc.example.net irc.example.net bob H :0 Bob Example\r\n",
    );
    assert_eq!(app.sessions[0].who_rows.len(), 1);
    let row = &app.sessions[0].who_rows[0];
    assert_eq!(row.nick, "bob");
    assert_eq!(row.channel, "#rust");
    assert_eq!(row.user, "bobby");
    assert_eq!(row.host, "irc.example.net");
    assert_eq!(row.flags, "H");
    assert_eq!(row.realname, "Bob Example");
}

#[test]
fn who_replies_past_the_cap_are_counted_not_stored() {
    use crate::session::MAX_WHO_ROWS;
    let mut app = IrcApp::for_test();
    for i in 0..MAX_WHO_ROWS + 3 {
        app.route_line(&format!(
            ":server 352 tester #big u h irc.example.net nick{i} H :0 Someone\r\n"
        ));
    }
    let s = &app.sessions[0];
    assert_eq!(s.who_rows.len(), MAX_WHO_ROWS);
    assert_eq!(s.who_dropped, 3);
    // the first replies are the ones kept
    assert_eq!(s.who_rows[0].nick, "nick0");
    assert_eq!(
        s.who_rows[MAX_WHO_ROWS - 1].nick,
        format!("nick{}", MAX_WHO_ROWS - 1)
    );
}

#[test]
fn slash_whois_resets_previous_result() {
    let mut app = IrcApp::for_test();
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.sessions[0].last_whois = Some(WhoisInfo {
        nick: "old".into(),
        ..Default::default()
    });
    app.ui.input = "/whois bob".into();
    app.handle_input();
    assert!(app.sessions[0].last_whois.is_none());
    assert!(app.sessions[0].whois_buf.is_none());
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => assert_eq!(raw, "WHOIS bob\r\n"),
        other => panic!("expected Send, got {other:?}"),
    }
}

#[test]
fn me_command_sends_framed_privmsg_and_echoes() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    let cmd_rx = crate::app::tests::wire_conn(&mut app);
    app.ui.active = app.channel_tab(0, 0);
    app.ui.input = "/me waves hello".into();
    app.handle_input();
    let sent = cmd_rx.try_recv().unwrap();
    match sent {
        crate::conn::Command::Send(raw) => {
            assert_eq!(raw, "PRIVMSG #test :\u{1}ACTION waves hello\u{1}\r\n");
        }
        other => panic!("expected Send, got {other:?}"),
    }
    // Local echo in the channel transcript.
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("* tester waves hello")));
}

#[test]
fn incoming_action_renders_as_star_line() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":alice!a@h PRIVMSG #test :\u{1}ACTION waves\u{1}\r\n");
    assert!(app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l == "* alice waves"));
    // No raw control bytes anywhere.
    assert!(!app.sessions[0].channels[0]
        .transcript
        .iter_text()
        .any(|l| l.contains('\u{1}')));
}

#[test]
fn parse_ctcp_splits_command_and_args() {
    // A bare CTCP command (no args) parses with an empty argument list.
    assert_eq!(parse_ctcp("\u{1}VERSION\u{1}"), Some(("VERSION", "")));
    assert_eq!(
        parse_ctcp("\u{1}ACTION waves hello\u{1}"),
        Some(("ACTION", "waves hello"))
    );
    // Surrounding whitespace is trimmed before the framing check.
    assert_eq!(
        parse_ctcp(" \u{1}PING irc.test\u{1} "),
        Some(("PING", "irc.test"))
    );
    // Not CTCP-framed at all.
    assert_eq!(parse_ctcp("plain text"), None);
    // The closing SOH is optional.
    assert_eq!(parse_ctcp("\u{1}ACTION waves"), Some(("ACTION", "waves")));
    // A bare SOH names no command.
    assert_eq!(parse_ctcp("\u{1}"), None);
    assert_eq!(parse_ctcp("\u{1}\u{1}"), None);
}

#[test]
fn an_unterminated_action_shows_as_an_action() {
    let mut app = IrcApp::for_test();
    app.route_line(":tester!t@host JOIN #test\r\n");
    app.route_line(":alice!a@h PRIVMSG #test :\u{1}ACTION waves\r\n");
    let last = app.sessions[0].channels[0].transcript.last().unwrap();
    assert_eq!(last.kind, crate::transcript::MessageKind::Action);
    assert_eq!(&*last.body, "waves");
}

#[test]
fn incoming_ctcp_reply_strips_framing() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h NOTICE tester :\u{1}VERSION 0xchat 0.1.0\u{1}\r\n");
    let dm = &app.sessions[0].dms[0].transcript;
    assert!(dm
        .iter_text()
        .any(|l| l.contains("[CTCP reply] bob: VERSION 0xchat 0.1.0")));
    assert!(!dm.iter_text().any(|l| l.contains('\u{1}')));
}

#[test]
fn a_ctcp_cannot_pass_for_one_of_our_status_lines() {
    let mut app = IrcApp::for_test();
    // with a DM open, the line lands there as it is, not wrapped like the
    // server log's `[*] bob tester: …`
    app.route_line(":bob!b@h PRIVMSG tester :hi\r\n");
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}error] connection lost\u{1}\r\n");
    let last = app.sessions[0].dms[0].transcript.last().unwrap();
    assert_eq!(&*last.body, "[CTCP] bob: error] connection lost");
}

#[test]
fn ctcp_query_opens_a_dm_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}PING irc.test\u{1}\r\n");
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("[CTCP] bob: PING irc.test")));
}

#[test]
fn a_users_notice_to_us_opens_a_dm_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":Zombie!z@h NOTICE tester :[#ZW-CHAT] welcome\r\n");
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("-Zombie: [#ZW-CHAT] welcome -")));
}

#[test]
fn server_and_nickserv_notices_stay_in_the_server_log() {
    let mut app = IrcApp::for_test();
    app.route_line(":irc.test NOTICE tester :*** You are connected\r\n");
    app.route_line(":NickServ!s@services NOTICE tester :This nickname is registered\r\n");
    app.route_line(":bob!b@h NOTICE #test :to the channel\r\n");
    // a bouncer replaying our own notice to NickServ
    app.route_line(":tester!t@h NOTICE NickServ :sent by us\r\n");
    // a prefix with no nick has no one to open a DM with
    app.route_line(":!x@h NOTICE tester :nameless\r\n");
    assert!(app.sessions[0].dms.is_empty());
    let log: Vec<String> = app.sessions[0].log.iter_text().collect();
    assert!(log.iter().any(|l| l.contains("You are connected")));
    assert!(log
        .iter()
        .any(|l| l.contains("This nickname is registered")));
}

#[test]
fn ctcp_action_still_opens_a_dm_tab() {
    let mut app = IrcApp::for_test();
    app.route_line(":bob!b@h PRIVMSG tester :\u{1}ACTION waves hello\u{1}\r\n");
    assert_eq!(app.sessions[0].dms.len(), 1);
    assert!(app.sessions[0].dms[0]
        .transcript
        .iter_text()
        .any(|l| l.contains("* bob waves hello")));
}

#[test]
fn me_without_target_or_text_prints_usage() {
    let mut app = IrcApp::for_test();
    app.ui.active = app.session_tab(0);
    app.ui.input = "/me".into();
    app.handle_input();
    assert!(app.sessions[0]
        .log
        .iter_text()
        .any(|l| l.contains("Usage: /me")));
}
