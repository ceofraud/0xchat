//! Input dispatch and local message echo.

use super::*;

impl IrcApp {
    pub fn handle_input(&mut self) {
        let input = std::mem::take(&mut self.ui.input);
        self.ui.tab_matches.clear();
        self.ui.tab_prefix.clear();
        self.ui.cmd_matches.clear();
        self.ui.cmd_index = 0;
        self.ui.cmd_dismissed_at = None;
        // A single-line input still receives newlines on paste. Each pasted
        // line is its own message (or command), exactly as if typed and sent
        // one by one — never raw text after a CR/LF on the wire.
        for line in input.split(['\r', '\n']) {
            let line = line.trim();
            if !line.is_empty() {
                self.submit_line(line.to_string());
            }
        }
    }

    /// Send one line of input: a `/command`, or chat text for the active tab.
    fn submit_line(&mut self, text: String) {
        // only slash commands are recalled with Arrow Up/Down — plain chat
        // would otherwise flood the history with conversation text
        if text.starts_with('/') && self.ui.input_history.last() != Some(&text) {
            self.ui.input_history.push(text.clone());
            // bounded: the popup renders every entry unvirtualized
            if self.ui.input_history.len() > MAX_INPUT_HISTORY {
                let excess = self.ui.input_history.len() - MAX_INPUT_HISTORY;
                self.ui.input_history.drain(..excess);
            }
        }
        self.ui.history_index = None;
        self.ui.history_draft.clear();

        if let Some(rest) = text.strip_prefix('/') {
            self.run_slash_command(rest);
            return;
        }

        // a DCC chat window sends directly over the DCC socket — no IRC
        // session needed, and it survives IRC disconnects
        if let Tab::DccChat(chat_id) = self.ui.active {
            let chat_idx = self.dcc.chat_index(chat_id);
            let session = chat_idx.map(|idx| self.dcc.chats[idx].session);
            let me = session
                .and_then(|sid| self.session(sid))
                .map(|s| s.current_nick.clone())
                .unwrap_or_default();
            let sent = self.dcc.send_chat_line(chat_id, &text);
            if sent {
                let at = crate::transcript::now_secs();
                if let Some(idx) = chat_idx {
                    self.dcc.chats[idx].chat(at, &me, &text);
                }
            } else if let Some(session) = session {
                if let Some(s) = self.session_mut(session) {
                    s.push_log("*** DCC chat is closed — cannot send.".into());
                }
            }
            return;
        }

        let Some(si) = self.active_session_index() else {
            return;
        };
        let Self {
            sessions,
            ui: UiState { active, .. },
            ..
        } = self;
        if let Some(s) = sessions.get_mut(si) {
            match *active {
                // echo is conditional on the send reaching the connection
                // thread — otherwise a message into a dropped session
                // looked sent when it wasn't. Same shape as DCC chat above.
                Tab::Private(_, id) => {
                    if let Some(idx) = s.dm_position(id) {
                        let me = s.current_nick.clone();
                        if s.send_line(format!("PRIVMSG {} :{}", s.dms[idx].nick, text)) {
                            let at = crate::transcript::now_secs();
                            s.dms[idx].transcript.chat(at, &me, &text);
                        } else {
                            s.dms[idx].push_line("*** Not connected — message not sent.".into());
                        }
                    }
                }
                Tab::Channel(_, id) => {
                    if let Some(idx) = s.channel_position(id) {
                        let me = s.current_nick.clone();
                        if s.send_line(format!("PRIVMSG {} :{}", s.channels[idx].name, text)) {
                            let at = crate::transcript::now_secs();
                            s.channels[idx].transcript.chat(at, &me, &text);
                        } else {
                            s.channels[idx]
                                .push_line("*** Not connected — message not sent.".into());
                        }
                    }
                }
                _ => {
                    s.push_log("Type /join <#channel> first, or use /msg <nick> <text>.".into());
                }
            }
        }
    }

    /// Interpret a `/...` command against the active session.
    pub fn run_slash_command(&mut self, rest: &str) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let (sessions, mut g) = self.global_mut();
        if let Some(s) = sessions.get_mut(si) {
            s.run_slash_command(rest, &mut g);
        }
    }
}
