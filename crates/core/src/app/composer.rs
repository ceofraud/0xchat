//! What the composer and the event strip above it read: app-level
//! notices, a session's "reconnect now", and how much of an IRC line the
//! text being typed would use.

use super::*;
use crate::format::{split_first_word, split_long_message};
use crate::model::{Notice, NoticeKind};
use crate::session::MESSAGE_LINE_MAX;

/// At most this many notices are kept; a new one pushes out the oldest.
const MAX_NOTICES: usize = 4;

/// How much of one IRC message line the composer's text uses — see
/// [`IrcApp::composer_budget`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineBudget {
    /// Bytes of message text typed (the longest line, for a multi-line paste).
    pub used: usize,
    /// Bytes of text that fit in one line to the current target.
    pub limit: usize,
    /// How many lines the longest typed line will be sent as.
    pub lines: usize,
}

impl IrcApp {
    /// Show a short app-level message (e.g. "Settings saved"). The
    /// frontend fades an [`NoticeKind::Info`] on its own and keeps an
    /// [`NoticeKind::Error`] until dismissed.
    pub fn notify(&mut self, kind: NoticeKind, text: impl Into<String>) {
        let text = text.into();
        // the same message again replaces the old one rather than stacking
        self.ui.notices.retain(|n| n.text != text);
        self.ui.next_notice_id += 1;
        self.ui.notices.push(Notice {
            id: self.ui.next_notice_id,
            kind,
            text,
            at: std::time::Instant::now(),
        });
        if self.ui.notices.len() > MAX_NOTICES {
            let excess = self.ui.notices.len() - MAX_NOTICES;
            self.ui.notices.drain(..excess);
        }
    }

    pub fn dismiss_notice(&mut self, id: u64) {
        self.ui.notices.retain(|n| n.id != id);
    }

    /// Fire session `si`'s armed reconnect now instead of waiting out the
    /// backoff — what the timer in [`IrcApp::tick`] does when it elapses.
    pub fn reconnect_now(&mut self, si: usize) {
        let Self {
            sessions,
            remembered_channels,
            waker,
            ui,
            ..
        } = self;
        if let Some(s) = sessions.get_mut(si) {
            s.reconnect_pending = false;
            s.do_connect(waker, remembered_channels, ui.auto_rejoin);
        }
    }

    /// How much of one message line the input's text would use, so the
    /// composer can warn before [`crate::session::ServerSession::send_line`]
    /// splits it. `None` when the text isn't a message: no registered
    /// session, no conversation open, a slash command other than
    /// `/me`/`/msg`/`/notice`, or a DCC chat (which has no line limit).
    pub fn composer_budget(&self) -> Option<LineBudget> {
        let s = &self.sessions[self.active_session_index()?];
        if !s.registered {
            return None;
        }
        let active_target = || match self.ui.active {
            Tab::Channel(_, id) => s.channel_by_id(id).map(|c| c.name.as_str()),
            Tab::Private(_, id) => s.dms.iter().find(|d| d.id == id).map(|d| d.nick.as_str()),
            _ => None,
        };
        let input = self.ui.input.trim_start();
        // (target, text, bytes the CTCP ACTION framing adds)
        let (target, text, framing) = match input.strip_prefix('/') {
            None => (active_target()?, input, 0),
            Some(rest) => {
                let (cmd, arg) = split_first_word(rest);
                match cmd.to_ascii_uppercase().as_str() {
                    "ME" | "ACTION" => (active_target()?, arg, "\u{1}ACTION \u{1}".len()),
                    "MSG" | "PRIVMSG" | "NOTICE" => {
                        let (target, text) = split_first_word(arg);
                        (target, text, 0)
                    }
                    _ => return None,
                }
            }
        };
        if target.is_empty() {
            return None;
        }
        // `PRIVMSG <target> :` — NOTICE is one byte shorter; err long
        let header = "PRIVMSG ".len() + target.len() + " :".len();
        let limit = MESSAGE_LINE_MAX.saturating_sub(header + framing);
        let longest = text
            .split(['\r', '\n'])
            .map(str::trim)
            .max_by_key(|l| l.len())
            .unwrap_or("");
        let used = longest.len();
        let lines = if used <= limit || limit == 0 {
            1
        } else {
            split_long_message(longest, limit).len()
        };
        Some(LineBudget { used, limit, lines })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registered_in_channel(name: &str) -> IrcApp {
        let mut app = IrcApp::for_test();
        app.sessions[0].registered = true;
        app.ensure_channel(name, "tester");
        let cid = app.sessions[0].channels[0].id;
        app.ui.active = Tab::Channel(app.sessions[0].id, cid);
        app
    }

    #[test]
    fn budget_matches_where_send_line_splits() {
        let mut app = registered_in_channel("#chan");
        // "PRIVMSG #chan :" is 15 bytes
        let limit = MESSAGE_LINE_MAX - 15;
        app.ui.input = "x".repeat(limit);
        let b = app.composer_budget().unwrap();
        assert_eq!((b.used, b.limit, b.lines), (limit, limit, 1));
        let line = format!("PRIVMSG #chan :{}", app.ui.input);
        assert_eq!(
            crate::format::split_message_line(&line, MESSAGE_LINE_MAX)
                .unwrap()
                .len(),
            1
        );
        app.ui.input.push('x');
        assert_eq!(app.composer_budget().unwrap().lines, 2);
    }

    #[test]
    fn budget_accounts_for_action_framing_and_msg_targets() {
        let mut app = registered_in_channel("#chan");
        app.ui.input = "/me waves".into();
        let b = app.composer_budget().unwrap();
        assert_eq!(b.used, 5);
        assert_eq!(b.limit, MESSAGE_LINE_MAX - 15 - 9);
        app.ui.input = "/msg someone hi".into();
        let b = app.composer_budget().unwrap();
        assert_eq!((b.used, b.limit), (2, MESSAGE_LINE_MAX - 17));
        app.ui.input = "/join #x".into();
        assert_eq!(app.composer_budget(), None);
    }

    #[test]
    fn budget_needs_a_registered_conversation() {
        let mut app = registered_in_channel("#chan");
        app.sessions[0].registered = false;
        assert_eq!(app.composer_budget(), None);
        app.sessions[0].registered = true;
        app.ui.active = Tab::Server(app.sessions[0].id);
        app.ui.input = "hello".into();
        assert_eq!(app.composer_budget(), None);
    }

    #[test]
    fn notify_dedupes_caps_and_dismisses() {
        let mut app = IrcApp::for_test();
        app.notify(NoticeKind::Info, "Settings saved");
        app.notify(NoticeKind::Info, "Settings saved");
        assert_eq!(app.ui.notices.len(), 1);
        for i in 0..10 {
            app.notify(NoticeKind::Error, format!("e{i}"));
        }
        assert_eq!(app.ui.notices.len(), MAX_NOTICES);
        assert_eq!(app.ui.notices.last().unwrap().text, "e9");
        let id = app.ui.notices[0].id;
        app.dismiss_notice(id);
        assert!(app.ui.notices.iter().all(|n| n.id != id));
    }
}
