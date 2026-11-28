//! `IrcApp` tests, grouped by the behaviour they cover.
//!
//! Split out of a single 5,400-line file; each submodule owns one area
//! and this file holds only what more than one of them needs.

mod completion;
mod connections;
mod dcc;
mod display;
mod formatting;
mod ircv3;
mod menus;
mod nickserv;
mod numerics;
mod routing;
mod servers;

use super::IrcApp;
use crate::config::ServerEntry;

/// Wire a real command channel so `send_raw` lines can be asserted.
pub(super) fn wire_conn(app: &mut IrcApp) -> std::sync::mpsc::Receiver<crate::conn::Command> {
    let (_tx, rx) = std::sync::mpsc::channel();
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel();
    app.sessions[0].conn = Some(crate::conn::Connection::from_channels(rx, cmd_tx));
    cmd_rx
}

pub(super) fn sample_server(name: &str, host: &str, nick: &str) -> ServerEntry {
    ServerEntry {
        name: name.into(),
        nick: nick.into(),
        username: "u".into(),
        realname: "R".into(),
        password: String::new(),
        account: String::new(),
        host: host.into(),
        port: "6667".into(),
        tls: false,
        require_valid_cert: false,
        auto_reconnect: false,
        auto_join: String::new(),
        override_identity: true,
        auto_connect: false,
        nickserv_password: String::new(),
        nickserv_account: String::new(),
    }
}
