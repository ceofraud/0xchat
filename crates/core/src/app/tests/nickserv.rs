//! NickServ: identify-then-join on connect, `477` handling and the setup
//! assistant.

use std::time::{Duration, Instant};

use crate::app::tests::{sample_server, wire_conn};
use crate::app::{IrcApp, NickServStep};
use crate::conn::Command;
use crate::model::AlertKind;

/// What was sent, without the lag probes `tick` sends on its own.
fn sent(rx: &std::sync::mpsc::Receiver<Command>) -> Vec<String> {
    rx.try_iter()
        .filter_map(|c| match c {
            Command::Send(raw) => Some(raw.trim_end().to_string()),
            _ => None,
        })
        .filter(|l| !l.starts_with("PING "))
        .collect()
}

fn log(app: &IrcApp) -> Vec<String> {
    app.sessions[0].log.iter_text().collect()
}

/// A session for a saved server with a NickServ password and an
/// auto-join, as `do_connect` would leave it.
fn with_password() -> (IrcApp, std::sync::mpsc::Receiver<Command>) {
    let mut app = IrcApp::for_test();
    let rx = wire_conn(&mut app);
    app.sessions[0].nickserv_password = "hunter2".into();
    app.sessions[0].auto_join = vec!["#secret".into()];
    (app, rx)
}

#[test]
fn identifies_on_welcome_and_holds_joins_until_confirmed() {
    let (mut app, rx) = with_password();
    app.route_line(":srv 001 tester :Welcome");
    assert_eq!(sent(&rx), ["PRIVMSG NickServ :IDENTIFY hunter2"]);
    assert!(app.sessions[0].nickserv_hold_until.is_some());

    app.route_line(":NickServ!s@services NOTICE tester :You are now identified for tester.");
    assert_eq!(sent(&rx), ["JOIN #secret"]);
    assert!(app.sessions[0].nickserv_identified);
    assert!(app.sessions[0].nickserv_hold_until.is_none());
    assert!(
        log(&app).iter().all(|l| !l.contains("hunter2")),
        "the password must never reach the transcript"
    );
}

#[test]
fn a_fallback_nick_identifies_to_the_nick_asked_for() {
    let (mut app, rx) = with_password();
    app.sessions[0].original_nick = "kestrel".into();
    app.route_line(":srv 001 kestrel_ :Welcome");
    assert_eq!(sent(&rx), ["PRIVMSG NickServ :IDENTIFY kestrel hunter2"]);
}

#[test]
fn a_manual_join_during_the_identify_waits_without_an_alert() {
    let (mut app, rx) = with_password();
    app.sessions[0].auto_join.clear();
    app.route_line(":srv 001 tester :Welcome");
    sent(&rx);
    app.route_line(":srv 477 tester #typed :Cannot join channel (+R)");
    assert!(app.sessions[0].alert.is_none());
    app.route_line(":NickServ!s@services NOTICE tester :You are now identified for tester.");
    assert_eq!(sent(&rx), ["JOIN #typed"]);
}

#[test]
fn rpl_loggedin_counts_as_identified() {
    let (mut app, rx) = with_password();
    app.route_line(":srv 001 tester :Welcome");
    sent(&rx);
    app.route_line(":srv 900 tester tester!t@h tester :You are now logged in as tester");
    assert_eq!(sent(&rx), ["JOIN #secret"]);
}

#[test]
fn a_sasl_login_skips_the_identify() {
    let (mut app, rx) = with_password();
    app.route_line(":srv 900 tester tester!t@h tester :You are now logged in as tester");
    app.route_line(":srv 001 tester :Welcome");
    assert_eq!(sent(&rx), ["JOIN #secret"]);
}

#[test]
fn held_joins_go_ahead_when_nickserv_stays_quiet() {
    let (mut app, rx) = with_password();
    app.route_line(":srv 001 tester :Welcome");
    sent(&rx);
    let later = Instant::now() + crate::session::IDENTIFY_HOLD + Duration::from_secs(1);
    app.tick_at(later);
    assert_eq!(sent(&rx), ["JOIN #secret"]);
    assert!(log(&app).iter().any(|l| l.contains("joining anyway")));
}

#[test]
fn a_refused_saved_password_raises_the_nickserv_alert_and_joins() {
    let (mut app, rx) = with_password();
    app.route_line(":srv 001 tester :Welcome");
    sent(&rx);
    app.route_line(":NickServ!s@services NOTICE tester :Invalid password for tester.");
    assert_eq!(sent(&rx), ["JOIN #secret"]);
    assert_eq!(
        app.sessions[0].alert.as_ref().map(|a| a.kind),
        Some(AlertKind::NickServ)
    );
}

#[test]
fn an_unverified_tls_link_withholds_the_password() {
    let (mut app, rx) = with_password();
    app.sessions[0].tls_unverified = true;
    app.route_line(":srv 001 tester :Welcome");
    assert_eq!(sent(&rx), ["JOIN #secret"]);
}

#[test]
fn needing_a_registered_nick_offers_the_assistant() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.ensure_channel("#THE.SOURCE", "tester");
    app.route_line(":srv 477 tester #THE.SOURCE :Cannot join channel (+R)");
    let alert = app.sessions[0].alert.clone().expect("an alert");
    assert_eq!(alert.kind, AlertKind::NickServ);
    assert!(alert.text.contains("#THE.SOURCE"), "{}", alert.text);
    assert_eq!(app.sessions[0].nickserv_pending_joins, ["#THE.SOURCE"]);

    // without a tab too
    app.route_line(":srv 477 tester #other :Cannot join channel (+R)");
    assert_eq!(
        app.sessions[0].nickserv_pending_joins,
        ["#THE.SOURCE", "#other"]
    );
}

#[test]
fn a_477_during_the_identify_hold_just_waits() {
    let (mut app, _rx) = with_password();
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(":srv 477 tester #late :Cannot join channel (+R)");
    assert!(app.sessions[0].alert.is_none());
    assert!(app.sessions[0]
        .nickserv_pending_joins
        .contains(&"#late".to_string()));
}

/// A registered session refused `#THE.SOURCE`, with a saved server for it.
fn refused() -> (IrcApp, std::sync::mpsc::Receiver<Command>) {
    let mut app = IrcApp::for_test();
    let mut srv = sample_server("Scene", "irc.test", "tester");
    srv.override_identity = false;
    app.servers.push(srv);
    let rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(":srv 477 tester #THE.SOURCE :Cannot join channel (+R)");
    sent(&rx);
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    (app, rx)
}

#[test]
fn the_assistant_registers_saves_and_joins() {
    let (mut app, rx) = refused();
    assert!(
        app.sessions[0].alert.is_none(),
        "opening it dismisses the alert"
    );
    let setup = app.ui.nickserv_setup.as_ref().expect("open");
    assert_eq!(setup.channel, "#THE.SOURCE");
    assert!(setup.register);

    app.nickserv_setup_submit(true, "", "s3cret", "me@example.com");
    assert_eq!(
        sent(&rx),
        ["PRIVMSG NickServ :REGISTER s3cret me@example.com"]
    );
    assert_eq!(
        app.ui.nickserv_setup.as_ref().unwrap().step,
        NickServStep::Waiting
    );

    app.route_line(
        ":NickServ!s@services NOTICE tester :tester is now registered to me@example.com, with the password s3cret.",
    );
    app.tick();
    let setup = app.ui.nickserv_setup.as_ref().unwrap();
    assert_eq!(setup.step, NickServStep::Done);
    assert!(setup.saved);
    assert_eq!(app.servers[0].nickserv_password, "s3cret");
    assert_eq!(app.servers[0].nickserv_account, "tester");
    assert_eq!(app.sessions[0].nickserv_password, "s3cret");
    assert_eq!(sent(&rx), ["JOIN #THE.SOURCE"]);
    assert!(log(&app).iter().all(|l| !l.contains("REGISTER s3cret")));
}

#[test]
fn the_assistant_identifies_to_another_account() {
    let (mut app, rx) = refused();
    app.nickserv_setup_submit(false, "kestrel", "pw", "");
    assert_eq!(sent(&rx), ["PRIVMSG NickServ :IDENTIFY kestrel pw"]);
    app.route_line(":srv 900 tester tester!t@h kestrel :You are now logged in as kestrel");
    app.tick();
    assert_eq!(
        app.ui.nickserv_setup.as_ref().unwrap().step,
        NickServStep::Done
    );
    assert_eq!(app.servers[0].nickserv_account, "kestrel");
    assert_eq!(sent(&rx), ["JOIN #THE.SOURCE"]);
}

#[test]
fn the_assistant_reports_a_refusal() {
    let (mut app, rx) = refused();
    app.nickserv_setup_submit(true, "", "pw", "");
    assert_eq!(sent(&rx), ["PRIVMSG NickServ :REGISTER pw"]);
    app.route_line(":NickServ!s@services NOTICE tester :Invalid parameters for REGISTER.");
    app.tick();
    let setup = app.ui.nickserv_setup.as_ref().unwrap();
    assert_eq!(setup.step, NickServStep::Failed);
    assert_eq!(
        setup.error.as_deref(),
        Some("Invalid parameters for REGISTER.")
    );
    assert_eq!(app.servers[0].nickserv_password, "", "nothing saved");
    app.nickserv_setup_back();
    assert_eq!(
        app.ui.nickserv_setup.as_ref().unwrap().step,
        NickServStep::Form
    );
}

#[test]
fn the_assistant_confirms_an_emailed_code() {
    let (mut app, rx) = refused();
    app.nickserv_setup_submit(true, "", "pw", "me@example.com");
    sent(&rx);
    app.route_line(":NickServ!s@services NOTICE tester :An email containing nickname activation instructions has been sent to me@example.com.");
    app.route_line(":NickServ!s@services NOTICE tester :To complete registration, type /msg NickServ VERIFY REGISTER tester <code>");
    app.tick();
    let setup = app.ui.nickserv_setup.as_ref().unwrap();
    assert_eq!(setup.step, NickServStep::Verify);
    assert!(setup.saved, "the account exists, so the password is kept");
    assert_eq!(app.servers[0].nickserv_password, "pw");

    // a mistyped code is said, and the code can be sent again
    app.nickserv_setup_verify("wrong1");
    sent(&rx);
    app.route_line(":NickServ!s@services NOTICE tester :Invalid passcode has been entered, please check the e-mail again, and retry.");
    app.tick();
    let setup = app.ui.nickserv_setup.as_ref().unwrap();
    assert_eq!(setup.step, NickServStep::Verify);
    assert!(setup
        .error
        .as_deref()
        .is_some_and(|e| e.contains("Invalid passcode")));

    app.nickserv_setup_verify("abc123");
    assert_eq!(
        sent(&rx),
        ["PRIVMSG NickServ :VERIFY REGISTER tester abc123"]
    );
    app.route_line(":NickServ!s@services NOTICE tester :tester has now been verified.");
    app.tick();
    assert_eq!(
        app.ui.nickserv_setup.as_ref().unwrap().step,
        NickServStep::Done
    );
}

#[test]
fn the_assistant_validates_before_sending() {
    let (mut app, rx) = refused();
    app.nickserv_setup_submit(true, "", "", "");
    assert!(app.ui.nickserv_setup.as_ref().unwrap().error.is_some());
    app.nickserv_setup_submit(true, "", "two words", "");
    assert!(app.ui.nickserv_setup.as_ref().unwrap().error.is_some());
    assert!(sent(&rx).is_empty());
    assert_eq!(
        app.ui.nickserv_setup.as_ref().unwrap().step,
        NickServStep::Form
    );
}

#[test]
fn saving_without_a_saved_server_adds_one() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    app.nickserv_setup_submit(false, "", "pw", "");
    app.nickserv_setup_save_anyway();
    assert_eq!(app.servers.len(), 1);
    assert_eq!(app.servers[0].host, "irc.test");
    assert_eq!(app.servers[0].nickserv_password, "pw");
    assert!(!app.servers[0].override_identity);
}

#[test]
fn editing_the_server_reaches_the_live_session() {
    let mut app = IrcApp::for_test();
    let mut srv = sample_server("Test", "irc.test", "tester");
    srv.port = "6667".into();
    app.servers.push(srv);
    app.begin_server_edit(Some(0));
    app.server_edit.as_mut().unwrap().nickserv_password = "new".into();
    assert!(app.apply_server_edit());
    assert_eq!(app.sessions[0].nickserv_password, "new");
}

const GREETING: &str = ":NickServ!s@services NOTICE tester :Welcome to CoreIRC, tester! Here on CoreIRC, we provide services to enable the registration of nicknames and channels! For details, type /msg NickServ help and /msg ChanServ help.";

#[test]
fn the_services_greeting_offers_the_assistant_once() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    let alert = app.sessions[0].alert.clone().expect("an alert");
    assert_eq!(alert.kind, AlertKind::NickServ);

    app.sessions[0].alert = None;
    app.route_line(GREETING);
    assert!(app.sessions[0].alert.is_none(), "dismissed stays dismissed");

    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    assert!(app.ui.nickserv_setup.as_ref().unwrap().register);
}

#[test]
fn a_registered_nick_notice_offers_identify() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    app.route_line(":NickServ!s@services NOTICE tester :This nickname is registered and protected. If it is your nick, type /msg NickServ IDENTIFY password.");
    let alert = app.sessions[0].alert.clone().expect("an alert");
    assert!(alert.text.contains("identify"), "{}", alert.text);
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    assert!(!app.ui.nickserv_setup.as_ref().unwrap().register);
}

#[test]
fn the_greeting_is_quiet_with_a_saved_password() {
    let (mut app, _rx) = with_password();
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    app.route_line(":NickServ!s@services NOTICE tester :You are now identified for tester.");
    app.route_line(GREETING);
    assert!(app.sessions[0].alert.is_none());
}

#[test]
fn the_greeting_keeps_a_477_alert() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(":srv 477 tester #THE.SOURCE :Cannot join channel (+R)");
    app.route_line(GREETING);
    let alert = app.sessions[0].alert.clone().expect("an alert");
    assert!(alert.text.contains("#THE.SOURCE"), "{}", alert.text);
}

#[test]
fn the_nickserv_menu_opens_the_assistant_or_sends_commands() {
    use crate::app::{MenuAction, NickServAction};
    let mut app = IrcApp::for_test();
    let rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    sent(&rx);

    app.apply_menu_action(MenuAction::NickServ(NickServAction::Identify));
    let setup = app.ui.nickserv_setup.as_ref().expect("open");
    assert!(!setup.register);
    assert_eq!(setup.step, NickServStep::Form);
    app.close_nickserv_setup();

    app.apply_menu_action(MenuAction::NickServ(NickServAction::Register));
    assert!(app.ui.nickserv_setup.as_ref().unwrap().register);
    app.close_nickserv_setup();

    app.apply_menu_action(MenuAction::NickServ(NickServAction::Verify));
    assert_eq!(
        app.ui.nickserv_setup.as_ref().unwrap().step,
        NickServStep::Verify
    );
    app.nickserv_setup_verify("abc123");
    assert_eq!(sent(&rx), ["PRIVMSG NickServ :CONFIRM abc123"]);
    app.close_nickserv_setup();

    app.apply_menu_action(MenuAction::NickServ(NickServAction::Info));
    app.apply_menu_action(MenuAction::NickServ(NickServAction::Help));
    app.sessions[0].nickserv_identified = true;
    app.apply_menu_action(MenuAction::NickServ(NickServAction::Logout));
    assert_eq!(
        sent(&rx),
        [
            "PRIVMSG NickServ :INFO tester",
            "PRIVMSG NickServ :HELP",
            "PRIVMSG NickServ :LOGOUT"
        ]
    );
    assert!(!app.sessions[0].nickserv_identified);
}

#[test]
fn a_greeting_after_the_assistant_was_opened_stays_quiet() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    app.route_line(GREETING);
    app.close_nickserv_setup();
    assert!(app.sessions[0].alert.is_none());
}

#[test]
fn a_reconnect_greets_again() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    app.sessions[0].alert = None;
    // the link drops (no auto-reconnect) and comes back
    app.sessions[0].auto_reconnect = false;
    let (tx, events) = std::sync::mpsc::channel();
    let (cmd_tx, _cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(events, cmd_tx));
    tx.send(crate::conn::Event::Disconnected).unwrap();
    app.drain_events();
    assert!(app.sessions[0].nickserv_prompt.is_none());
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    assert_eq!(
        app.sessions[0].alert.as_ref().map(|a| a.kind),
        Some(AlertKind::NickServ)
    );
}

#[test]
fn each_opening_is_numbered() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    let first = app.ui.nickserv_setup.as_ref().unwrap().opened;
    app.open_nickserv_setup(id);
    assert_ne!(app.ui.nickserv_setup.as_ref().unwrap().opened, first);
}

#[test]
fn a_registered_nick_notice_after_opening_still_picks_identify() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    app.close_nickserv_setup();
    app.route_line(":NickServ!s@services NOTICE tester :This nickname is registered and protected. If it is your nick, type /msg NickServ IDENTIFY password.");
    assert!(app.sessions[0].alert.is_none(), "no nagging once opened");
    app.open_nickserv_setup(id);
    assert!(!app.ui.nickserv_setup.as_ref().unwrap().register);
}

#[test]
fn a_registered_nick_notice_keeps_a_477_alert_raised_after_the_greeting() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    app.route_line(":srv 477 tester #THE.SOURCE :Cannot join channel (+R)");
    app.route_line(":NickServ!s@services NOTICE tester :This nickname is registered and protected. If it is your nick, type /msg NickServ IDENTIFY password.");
    let alert = app.sessions[0].alert.clone().expect("an alert");
    assert!(alert.text.contains("#THE.SOURCE"), "{}", alert.text);
    let id = app.sessions[0].id;
    app.open_nickserv_setup(id);
    assert!(!app.ui.nickserv_setup.as_ref().unwrap().register);
}

#[test]
fn a_nick_change_onto_a_registered_nick_replaces_the_greeting_alert() {
    let mut app = IrcApp::for_test();
    let _rx = wire_conn(&mut app);
    app.route_line(":srv 001 tester :Welcome");
    app.route_line(GREETING);
    app.route_line(":tester!u@h NICK :bob");
    app.route_line(":NickServ!s@services NOTICE bob :This nickname is registered. Please choose a different nickname, or identify via /msg NickServ identify <password>.");
    let alert = app.sessions[0].alert.clone().expect("an alert");
    assert_eq!(alert.text, "bob is registered — identify with NickServ");
}
