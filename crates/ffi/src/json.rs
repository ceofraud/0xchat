//! Small JSON conversions shared by the snapshot and the RPC methods.

use irc_proto::color::Rgb;
use irc_proto::mirc::StyledRun;
use oxchat_core::ids::{ChannelId, DccChatId, DmId, SessionId};
use oxchat_core::model::Tab;
use serde_json::{json, Value};

/// `#rrggbb`.
pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

pub fn tab_json(tab: &Tab) -> Value {
    match tab {
        Tab::Connect => json!({"k": "connect"}),
        Tab::Server(s) => json!({"k": "server", "s": s.get()}),
        Tab::ChannelList(s) => json!({"k": "channelList", "s": s.get()}),
        Tab::Motd(s) => json!({"k": "motd", "s": s.get()}),
        Tab::Channel(s, c) => json!({"k": "channel", "s": s.get(), "c": c.get()}),
        Tab::Private(s, d) => json!({"k": "private", "s": s.get(), "d": d.get()}),
        Tab::Dcc => json!({"k": "dcc"}),
        Tab::DccChat(d) => json!({"k": "dccChat", "d": d.get()}),
        Tab::XdccBrowser => json!({"k": "xdcc"}),
    }
}

pub fn tab_from(v: &Value) -> Option<Tab> {
    let id = |key: &str| v.get(key).and_then(Value::as_u64);
    Some(match v.get("k")?.as_str()? {
        "connect" => Tab::Connect,
        "server" => Tab::Server(SessionId::new(id("s")?)),
        "channelList" => Tab::ChannelList(SessionId::new(id("s")?)),
        "motd" => Tab::Motd(SessionId::new(id("s")?)),
        "channel" => Tab::Channel(SessionId::new(id("s")?), ChannelId::new(id("c")?)),
        "private" => Tab::Private(SessionId::new(id("s")?), DmId::new(id("d")?)),
        "dcc" => Tab::Dcc,
        "dccChat" => Tab::DccChat(DccChatId::new(id("d")?)),
        "xdcc" => Tab::XdccBrowser,
        _ => return None,
    })
}

pub fn run_json(r: &StyledRun) -> Value {
    let mut o = json!({"t": r.text, "c": hex(r.color)});
    let m = o.as_object_mut().unwrap();
    if let Some(bg) = r.bg {
        m.insert("bg".into(), json!(hex(bg)));
    }
    if r.bold {
        m.insert("b".into(), json!(true));
    }
    if r.italic {
        m.insert("i".into(), json!(true));
    }
    if r.underline {
        m.insert("u".into(), json!(true));
    }
    o
}

pub fn runs_json(runs: &[StyledRun]) -> Value {
    Value::Array(runs.iter().map(run_json).collect())
}

/// UTF-16 offset of the `chars`-th character of `text`: Swift's `NSString`
/// ranges count UTF-16 units, the engine's offsets count characters.
pub fn utf16_at(text: &str, chars: usize) -> usize {
    text.chars().take(chars).map(char::len_utf16).sum()
}

pub fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args.get(key).and_then(Value::as_str).unwrap_or("")
}

pub fn u64_arg(args: &Value, key: &str) -> Option<u64> {
    args.get(key).and_then(Value::as_u64)
}

pub fn bool_arg(args: &Value, key: &str) -> bool {
    args.get(key).and_then(Value::as_bool).unwrap_or(false)
}
