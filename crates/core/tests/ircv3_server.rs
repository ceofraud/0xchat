//! IRCv3 end to end against a real server: the whole engine (socket
//! thread, CAP/SASL negotiation, routing) connects to a local Ergo while
//! raw-socket bots produce the traffic each capability brings.
//!
//! `#[ignore]`d because it needs that server. Start one and run:
//!
//! ```sh
//! podman run -d --name ergo -p 127.0.0.1:6668:6667 ghcr.io/ergochat/ergo:stable
//! cargo test -p oxchat-core --test ircv3_server -- --ignored
//! ```
//!
//! `OXCHAT_IRCV3_SERVER` (`host:port`) points it elsewhere. Accounts and
//! the channel get fresh names on every run.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use oxchat_core::app::IrcApp;
use oxchat_core::wake::Waker;

fn server() -> String {
    std::env::var("OXCHAT_IRCV3_SERVER").unwrap_or_else(|_| "127.0.0.1:6668".into())
}

/// A minimal client for producing traffic: registers (optionally with
/// capabilities and SASL PLAIN) and answers PINGs while waiting.
struct Bot {
    out: TcpStream,
    lines: BufReader<TcpStream>,
}

impl Bot {
    fn connect(nick: &str, caps: &[&str], sasl: Option<(&str, &str)>) -> Bot {
        let out = TcpStream::connect(server()).expect("is the IRCv3 server running?");
        out.set_read_timeout(Some(Duration::from_millis(200)))
            .unwrap();
        let lines = BufReader::new(out.try_clone().unwrap());
        let mut bot = Bot { out, lines };
        let negotiate = !caps.is_empty() || sasl.is_some();
        if negotiate {
            bot.send("CAP LS 302");
        }
        bot.send(&format!("NICK {nick}"));
        bot.send(&format!("USER {nick} 0 * :{nick} bot"));
        if negotiate {
            let mut req: Vec<&str> = caps.to_vec();
            if sasl.is_some() {
                req.push("sasl");
            }
            bot.send(&format!("CAP REQ :{}", req.join(" ")));
            bot.wait(" ACK ");
            if let Some((account, password)) = sasl {
                bot.send("AUTHENTICATE PLAIN");
                bot.wait("AUTHENTICATE +");
                let payload = base64(format!("\0{account}\0{password}").as_bytes());
                bot.send(&format!("AUTHENTICATE {payload}"));
                bot.wait(" 903 ");
            }
            bot.send("CAP END");
        }
        bot.wait(" 001 ");
        bot
    }

    fn send(&mut self, line: &str) {
        self.out
            .write_all(format!("{line}\r\n").as_bytes())
            .unwrap();
    }

    /// Read until a line contains `needle`, returning it.
    fn wait(&mut self, needle: &str) -> String {
        let deadline = Instant::now() + Duration::from_secs(10);
        let mut line = String::new();
        let mut seen = Vec::new();
        while Instant::now() < deadline {
            line.clear();
            match self.lines.read_line(&mut line) {
                Ok(0) => panic!("server closed the bot's connection; saw {seen:#?}"),
                Ok(_) => {
                    seen.push(line.trim_end().to_string());
                    if let Some(rest) = line.strip_prefix("PING") {
                        self.send(&format!("PONG{}", rest.trim_end()));
                    }
                    if line.contains(needle) {
                        return line.trim_end().to_string();
                    }
                }
                Err(_) => {}
            }
        }
        panic!("bot timed out waiting for {needle:?}; saw {seen:#?}");
    }
}

fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for c in data.chunks(3) {
        let n = (c[0] as u32) << 16
            | (*c.get(1).unwrap_or(&0) as u32) << 8
            | *c.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            out.push(if i <= c.len() {
                A[(n >> (18 - 6 * i)) as usize & 63] as char
            } else {
                '='
            });
        }
    }
    out
}

/// Register `account` with NickServ (Ergo's default config allows it).
fn register(account: &str, password: &str) {
    let mut bot = Bot::connect(account, &[], None);
    bot.send(&format!("NS REGISTER {password}"));
    bot.wait("Account created");
    bot.send("QUIT");
}

/// Drain engine events until `done` holds, or panic after a while.
fn pump_until(app: &mut IrcApp, what: &str, done: impl Fn(&IrcApp) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while Instant::now() < deadline {
        app.drain_events();
        if done(app) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    let log: Vec<String> = app.sessions[0].log.iter_text().collect();
    panic!("timed out waiting for {what}; server log: {log:#?}");
}

fn log_has(app: &IrcApp, needle: &str) -> bool {
    app.sessions[0].log.iter_text().any(|l| l.contains(needle))
}

fn channel_has(app: &IrcApp, needle: &str) -> bool {
    app.sessions[0]
        .channels
        .first()
        .is_some_and(|c| c.transcript.iter_text().any(|l| l.contains(needle)))
}

#[test]
#[ignore = "needs a local IRCv3 server (Ergo); see the module docs"]
fn ircv3_end_to_end_against_ergo() {
    // microseconds, not sub-second nanos: macOS clocks tick in whole
    // microseconds, so `nanos % N` repeats, and Ergo keeps the accounts of
    // earlier runs
    let id = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_micros()
        % 100_000_000;
    let (me, alice, carol) = (format!("ox{id}"), format!("al{id}"), format!("ca{id}"));
    let bob = format!("bo{id}");
    // Ergo reserves a registered account's own nick, so carol connects
    // under another one; identifying renames her to the account (a NICK
    // the client must apply before the ACCOUNT that follows it)
    let carol_nick = format!("cn{id}");
    let chan = format!("#v3test{id}");
    register(&me, "mepass");
    register(&alice, "alicepass");
    register(&carol, "carolpass");

    // ---- negotiation and SASL ----
    let mut app = IrcApp::for_test();
    {
        let s = &mut app.sessions[0];
        let (host, port) = server()
            .rsplit_once(':')
            .map(|(h, p)| (h.to_string(), p.to_string()))
            .unwrap();
        s.set_target(host, port, false);
        s.nick.clone_from(&me);
        s.username = "oxtest".into();
        s.realname = "0xchat IRCv3 test".into();
        s.account.clone_from(&me);
        s.password = "mepass".into();
        s.do_connect(&Waker::noop(), &HashMap::new(), false);
    }
    pump_until(&mut app, "registration", |a| a.sessions[0].registered);
    for cap in [
        "sasl",
        "server-time",
        "multi-prefix",
        "message-tags",
        "cap-notify",
        "away-notify",
        "account-notify",
        "extended-join",
        "chghost",
        "invite-notify",
        "batch",
    ] {
        assert!(
            app.sessions[0].has_cap(cap),
            "{cap} not enabled; enabled: {:?}",
            app.sessions[0].caps
        );
    }
    assert!(
        !app.sessions[0].has_cap("echo-message"),
        "echo-message is never requested"
    );
    pump_until(&mut app, "SASL login line", |a| {
        log_has(a, &format!("SASL: logged in as {me}"))
    });
    assert!(log_has(&app, "Capabilities enabled: sasl server-time"));

    // ---- extended-join: the account rides on JOIN ----
    app.sessions[0].send_raw(format!("JOIN {chan}\r\n"));
    pump_until(&mut app, "own join", |a| a.sessions[0].channels.len() == 1);
    let member = |a: &IrcApp, nick: &str| a.sessions[0].channels[0].users.by_name(nick).cloned();
    pump_until(&mut app, "own account", |a| {
        member(a, &me).is_some_and(|u| u.account.as_deref() == Some(me.as_str()))
    });

    let mut alice_bot = Bot::connect(&alice, &[], Some((&alice, "alicepass")));
    alice_bot.send(&format!("JOIN {chan}"));
    pump_until(&mut app, "alice's account from her JOIN", |a| {
        member(a, &alice).is_some_and(|u| u.account.as_deref() == Some(alice.as_str()))
    });

    let mut bob_bot = Bot::connect(&bob, &["message-tags"], None);
    bob_bot.send(&format!("JOIN {chan}"));
    pump_until(&mut app, "bob joined", |a| member(a, &bob).is_some());
    assert_eq!(
        member(&app, &bob).unwrap().account,
        None,
        "bob has no account"
    );

    // ---- account-notify ----
    let mut carol_bot = Bot::connect(&carol_nick, &[], None);
    carol_bot.send(&format!("JOIN {chan}"));
    pump_until(&mut app, "carol joined", |a| {
        member(a, &carol_nick).is_some()
    });
    carol_bot.send(&format!("NS IDENTIFY {carol} carolpass"));
    pump_until(&mut app, "carol's ACCOUNT", |a| {
        member(a, &carol).is_some_and(|u| u.account.as_deref() == Some(carol.as_str()))
    });
    assert!(
        member(&app, &carol_nick).is_none(),
        "renamed, not duplicated"
    );
    // (Ergo's NickServ has no LOGOUT; the logged-out `*` is bob's JOIN above)

    // ---- away-notify, and the DM it reports to ----
    bob_bot.send(&format!("PRIVMSG {me} :hi"));
    pump_until(&mut app, "bob's DM", |a| {
        a.sessions[0].dm_index(&bob).is_some()
    });
    bob_bot.send("AWAY :gone fishing");
    pump_until(&mut app, "bob away", |a| {
        member(a, &bob).is_some_and(|u| u.away)
    });
    bob_bot.send("AWAY");
    pump_until(&mut app, "bob back", |a| {
        member(a, &bob).is_some_and(|u| !u.away)
    });
    let dm = app.sessions[0].dm_index(&bob).unwrap();
    let dm_lines: Vec<String> = app.sessions[0].dms[dm].transcript.iter_text().collect();
    assert!(
        dm_lines.contains(&format!("*** {bob} is away: gone fishing"))
            && dm_lines.contains(&format!("*** {bob} is back")),
        "{dm_lines:?}"
    );

    // ---- invite-notify: alice invites someone outside the channel ----
    let erin = format!("er{id}");
    let mut erin_bot = Bot::connect(&erin, &[], None);
    alice_bot.send(&format!("INVITE {erin} {chan}"));
    erin_bot.wait(" INVITE ");
    pump_until(&mut app, "invite-notify line", |a| {
        channel_has(a, &format!("{alice} invited {erin} to {chan}"))
    });
    assert!(app.sessions[0].pending_invites.is_empty());

    // ---- TAGMSG is silent; a chathistory batch routes as usual ----
    bob_bot.send(&format!("@+typing=active TAGMSG {chan}"));
    app.sessions[0].send_raw(format!("CHATHISTORY LATEST {chan} * 10\r\n"));
    // ---- a real standard reply ----
    app.sessions[0].send_raw(format!("REDACT {chan} nosuchmsgid\r\n"));
    pump_until(&mut app, "FAIL REDACT", |a| log_has(a, "[fail] REDACT"));

    // nothing a capability brings may leak through as a raw line (a line
    // still in wire form, whose command is one of these)
    let mut shown: Vec<String> = app.sessions[0].log.iter_text().collect();
    shown.extend(app.sessions[0].channels[0].transcript.iter_text());
    let leaked: Vec<&String> = shown
        .iter()
        .filter(|l| l.starts_with(':') || l.starts_with('@'))
        .filter(|l| {
            l.split_whitespace().take(3).any(|t| {
                [
                    "CAP",
                    "AWAY",
                    "ACCOUNT",
                    "TAGMSG",
                    "BATCH",
                    "AUTHENTICATE",
                    "FAIL",
                ]
                .contains(&t)
            })
        })
        .collect();
    assert!(leaked.is_empty(), "raw IRCv3 lines shown: {leaked:#?}");

    // ---- netsplits can't happen on one server; QUIT stays per-member ----
    carol_bot.send("QUIT :bye");
    pump_until(&mut app, "carol's quit", |a| {
        channel_has(a, &format!("{carol} quit"))
    });

    app.sessions[0].disconnect();
    pump_until(&mut app, "disconnect", |a| !a.sessions[0].connected);
    assert!(app.sessions[0].caps.is_empty());
    drop((alice_bot, bob_bot, erin_bot));
}
