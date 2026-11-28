//! Slash-command registry, the completion popup, and nick
//! tab-completion.

use crate::app::IrcApp;
use crate::format::{command_matches, parse_names, SLASH_COMMANDS};
use crate::model::DEFAULT_PREFIX_MODES;

#[test]
fn command_matches_filters_by_prefix_case_insensitively() {
    assert_eq!(
        command_matches("jo")
            .iter()
            .map(|c| c.name)
            .collect::<Vec<_>>(),
        vec!["join"]
    );
    assert_eq!(
        command_matches("JO")
            .iter()
            .map(|c| c.name)
            .collect::<Vec<_>>(),
        vec!["join"]
    );
    assert_eq!(command_matches("").len(), SLASH_COMMANDS.len());
    assert!(command_matches("zzz").is_empty());
}

#[test]
fn slash_commands_registry_is_sorted_and_deduped() {
    let names: Vec<&str> = SLASH_COMMANDS.iter().map(|c| c.name).collect();
    let mut sorted = names.clone();
    sorted.sort();
    assert_eq!(names, sorted, "SLASH_COMMANDS must stay sorted by name");
    let mut deduped = names.clone();
    deduped.dedup();
    assert_eq!(names.len(), deduped.len(), "no duplicate command names");
}

#[test]
fn slash_commands_registry_covers_every_documented_and_dispatched_command() {
    // Every command dispatched in session.rs or documented in the README
    // must be discoverable here, or the two silently drift apart.
    let expected = [
        "join", "part", "msg", "notice", "list", "names", "topic", "nick", "whois", "whowas", "me",
        "away", "quit", "dcc", "who", "mode",
    ];
    let names: Vec<&str> = SLASH_COMMANDS.iter().map(|c| c.name).collect();
    for cmd in expected {
        assert!(names.contains(&cmd), "SLASH_COMMANDS is missing /{cmd}");
    }
}

#[test]
fn names_reply_keeps_status_prefixes_and_sorts() {
    // Status prefixes kept, casing preserved, sorted case-insensitively.
    let names: Vec<String> =
        parse_names("@Alice +bob carol %dave ~erin &frank", DEFAULT_PREFIX_MODES)
            .iter()
            .map(|u| u.display_with(DEFAULT_PREFIX_MODES))
            .collect();
    assert_eq!(
        names,
        vec!["@Alice", "+bob", "carol", "%dave", "~erin", "&frank"]
    );
    let parsed = parse_names("Zed alice Bob", DEFAULT_PREFIX_MODES);
    assert_eq!(
        parsed.iter().map(|u| u.nick.as_str()).collect::<Vec<_>>(),
        vec!["alice", "Bob", "Zed"]
    );
}

#[test]
fn tab_completion_cycles_nicks_and_adds_colon() {
    let mut app = IrcApp::for_test();
    app.sessions[0].current_nick = "tester".into();
    app.ensure_channel("#test", "tester");
    app.route_line(":server 353 tester = #test :alice alfred bob tester\r\n");
    app.ui.active = app.channel_tab(0, 0);
    app.ui.input = "al".into();
    // alfred sorts before alice.
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "alfred: ");
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "alice: ");
    app.cycle_tab_completion(true);
    assert_eq!(app.ui.input, "alfred: ");
    // The completion cycle is remembered while the prefix is unchanged.
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "alice: ");
}

#[test]
fn tab_completion_inside_sentence_uses_space_separator() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    app.route_line(":server 353 tester = #test :alice bob\r\n");
    app.ui.active = app.channel_tab(0, 0);
    app.ui.input = "hey al".into();
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "hey alice");
    // Ourselves are never completed (tester matches only itself → no change).
    app.ui.input = "tester".into();
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "tester");
}

#[test]
fn tab_completion_in_dm_completes_dm_partner() {
    let mut app = IrcApp::for_test();
    app.ensure_dm("bob");
    app.ui.active = app.private_tab(0, 0);
    app.ui.input = "bo".into();
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "bob: ");
}

#[test]
fn tab_completion_resets_on_handle_input() {
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    app.route_line(":server 353 tester = #test :alice bob\r\n");
    app.ui.active = app.channel_tab(0, 0);
    app.ui.input = "al".into();
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "alice: ");
    // Sending clears the cycle state so a later Tab starts fresh.
    app.ui.input = "hello".into();
    app.handle_input();
    assert!(app.ui.tab_matches.is_empty());
    assert!(app.ui.tab_prefix.is_empty());
}

#[test]
fn command_popup_opens_on_bare_slash_and_narrows_as_typed() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/".into();
    app.refresh_command_completion();
    assert_eq!(app.ui.cmd_matches.len(), SLASH_COMMANDS.len());
    app.ui.input = "/jo".into();
    app.refresh_command_completion();
    assert_eq!(
        app.ui
            .cmd_matches
            .iter()
            .map(|c| c.name)
            .collect::<Vec<_>>(),
        vec!["join"]
    );
}

#[test]
fn command_popup_closes_once_arguments_start_or_input_is_plain_text() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/join #rust".into();
    app.refresh_command_completion();
    assert!(app.ui.cmd_matches.is_empty());
    app.ui.input = "hello".into();
    app.refresh_command_completion();
    assert!(app.ui.cmd_matches.is_empty());
}

#[test]
fn move_command_selection_wraps_both_directions() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/".into();
    app.refresh_command_completion();
    let n = app.ui.cmd_matches.len();
    assert!(n > 1, "registry needs multiple entries for a wrap test");
    app.ui.cmd_index = 0;
    app.move_command_selection(true); // back
    assert_eq!(app.ui.cmd_index, n - 1);
    app.move_command_selection(false); // forward
    assert_eq!(app.ui.cmd_index, 0);
}

#[test]
fn accept_command_completion_fills_input_and_closes_popup() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/jo".into();
    app.refresh_command_completion();
    app.ui.cmd_index = 0;
    app.ui.focus_input = false;
    app.accept_command_completion();
    assert_eq!(app.ui.input, "/join ");
    assert!(app.ui.cmd_matches.is_empty());
    assert!(app.ui.focus_input);
}

#[test]
fn escape_dismisses_popup_until_input_changes() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/jo".into();
    app.refresh_command_completion();
    assert!(!app.ui.cmd_matches.is_empty());
    app.ui.cmd_dismissed_at = Some(app.ui.input.clone());
    app.ui.cmd_matches.clear();
    app.refresh_command_completion();
    assert!(app.ui.cmd_matches.is_empty());
    app.ui.input = "/joi".into();
    app.refresh_command_completion();
    assert!(!app.ui.cmd_matches.is_empty());
}

#[test]
fn handle_input_clears_command_completion_state() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/jo".into();
    app.refresh_command_completion();
    app.ui.cmd_dismissed_at = Some("/x".into());
    app.ui.input = "/join #test".into();
    app.handle_input();
    assert!(app.ui.cmd_matches.is_empty());
    assert_eq!(app.ui.cmd_index, 0);
    assert!(app.ui.cmd_dismissed_at.is_none());
}

#[test]
fn handle_input_records_only_slash_commands_in_history() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/list".into();
    app.handle_input();
    // Plain chat text is never recorded — only slash commands are recalled.
    app.ui.input = "hello there".into();
    app.handle_input();
    assert_eq!(app.ui.input_history, vec!["/list".to_string()]);
    app.ui.input = "/whois bob".into();
    app.handle_input();
    assert_eq!(
        app.ui.input_history,
        vec!["/list".to_string(), "/whois bob".to_string()]
    );
    // Consecutive duplicates aren't recorded twice.
    app.ui.input = "/whois bob".into();
    app.handle_input();
    assert_eq!(
        app.ui.input_history,
        vec!["/list".to_string(), "/whois bob".to_string()]
    );
}

#[test]
fn arrow_up_down_recalls_input_history() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/list".into();
    app.handle_input();
    app.ui.input = "/join #test".into();
    app.handle_input();
    app.ui.input = "draft in progress".into();

    app.history_prev();
    assert_eq!(app.ui.input, "/join #test");
    app.history_prev();
    assert_eq!(app.ui.input, "/list");
    // Already at the oldest entry: stays put.
    app.history_prev();
    assert_eq!(app.ui.input, "/list");

    app.history_next();
    assert_eq!(app.ui.input, "/join #test");
    app.history_next();
    assert_eq!(app.ui.input, "draft in progress");
    // Already back at the live draft: stays put.
    app.history_next();
    assert_eq!(app.ui.input, "draft in progress");
}

#[test]
fn history_prev_with_empty_history_is_a_no_op() {
    let mut app = IrcApp::for_test();
    app.ui.input = "still typing".into();
    app.history_prev();
    assert_eq!(app.ui.input, "still typing");
}

#[test]
fn history_select_jumps_to_a_clicked_row_and_saves_the_draft() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/list".into();
    app.handle_input();
    app.ui.input = "/join #test".into();
    app.handle_input();
    app.ui.input = "/part".into();
    app.handle_input();
    app.ui.input = "draft".into();

    app.history_select(0);
    assert_eq!(app.ui.input, "/list");
    assert_eq!(app.ui.history_index, Some(0));
    // Jumping again while already browsing doesn't clobber the saved draft.
    app.history_select(2);
    assert_eq!(app.ui.input, "/part");
    assert_eq!(app.ui.history_draft, "draft");
}

#[test]
fn history_cancel_restores_the_draft_and_stops_browsing() {
    let mut app = IrcApp::for_test();
    app.ui.input = "/list".into();
    app.handle_input();
    app.ui.input = "unsent draft".into();
    app.history_prev();
    assert_eq!(app.ui.input, "/list");
    app.history_cancel();
    assert_eq!(app.ui.input, "unsent draft");
    assert!(app.ui.history_index.is_none());
    // Canceling again while not browsing is a no-op.
    app.history_cancel();
    assert_eq!(app.ui.input, "unsent draft");
}

#[test]
fn command_popup_enter_completes_and_submits_in_one_press() {
    // Enter must complete the command and submit it in one press, not two.
    let mut app = IrcApp::for_test();
    app.ui.input = "/lis".into();
    app.refresh_command_completion();
    assert!(!app.ui.cmd_matches.is_empty());
    app.accept_command_completion();
    assert_eq!(app.ui.input, "/list ");
    app.handle_input();
    assert_eq!(app.ui.input, "");
    assert_eq!(app.ui.input_history, vec!["/list".to_string()]);
}

#[test]
fn nick_tab_completion_still_works_after_a_slash_command() {
    // The command popup only looks at the first word; the Tab cycler on
    // later words must keep working.
    let mut app = IrcApp::for_test();
    app.ensure_channel("#test", "tester");
    app.route_line(":server 353 tester = #test :alice bob\r\n");
    app.ui.active = app.channel_tab(0, 0);
    app.ui.input = "/msg al".into();
    app.refresh_command_completion();
    assert!(
        app.ui.cmd_matches.is_empty(),
        "a space means args, not a command name"
    );
    app.cycle_tab_completion(false);
    assert_eq!(app.ui.input, "/msg alice");
}

/// Command recall must stay bounded: the history popup renders every entry
/// unvirtualized, so an unbounded list would grow for the process's whole life.
#[test]
fn input_history_is_capped_keeping_the_most_recent() {
    use crate::app::MAX_INPUT_HISTORY;
    let mut app = IrcApp::for_test();
    for i in 0..(MAX_INPUT_HISTORY + 50) {
        app.ui.input = format!("/echo {i}");
        app.handle_input();
    }
    assert_eq!(app.ui.input_history.len(), MAX_INPUT_HISTORY);
    assert_eq!(
        app.ui.input_history.last().map(String::as_str),
        Some(format!("/echo {}", MAX_INPUT_HISTORY + 49).as_str()),
        "the newest command must survive"
    );
    assert_eq!(
        app.ui.input_history.first().map(String::as_str),
        Some("/echo 50"),
        "the oldest 50 must have been dropped"
    );
}
