//! The NickServ setup assistant: register the current nick (or identify
//! to an existing account), follow what NickServ answers, and save the
//! password to the saved server so later connects identify on their own.

use super::*;
use crate::session::{classify_reply_ignoring, identify_line, ReplyKind, SetupPrompt};

/// The Actions ▸ NickServ menu, for the active tab's server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NickServAction {
    /// The assistant, on "Register".
    Register,
    /// The assistant, on "I already have an account".
    Identify,
    /// The assistant's code step, for a code emailed earlier.
    Verify,
    /// `INFO <nick>`: NickServ answers in the transcript.
    Info,
    /// `LOGOUT`.
    Logout,
    /// `HELP`.
    Help,
}

/// Where the assistant is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NickServStep {
    /// Choosing register/identify and entering the password.
    Form,
    /// The request went out; waiting for NickServ's answer.
    Waiting,
    /// Registered, but NickServ wants a code sent by email confirmed.
    Verify,
    /// Identified (or registered) and the password is saved.
    Done,
    /// NickServ refused; `error` says why.
    Failed,
}

/// The open assistant — see [`UiState::nickserv_setup`].
#[derive(Clone, Debug)]
pub struct NickServSetup {
    pub session: SessionId,
    /// [`UiState::nickserv_opened`] when this one opened.
    pub opened: u64,
    /// The channel that asked for a registered nick, if one did.
    pub channel: String,
    /// Our nick when the assistant opened: what gets registered.
    pub nick: String,
    pub step: NickServStep,
    /// The last request was `REGISTER` (else `IDENTIFY`).
    pub register: bool,
    pub account: String,
    /// Kept for saving once NickServ accepts it; never shown back.
    password: String,
    /// NickServ replies from this count on belong to this assistant.
    pub replies_from: u64,
    /// Replies up to this count have already been read.
    checked_upto: u64,
    /// NickServ asked for `VERIFY REGISTER` (Atheme) rather than
    /// `CONFIRM` (Anope).
    verify_register: bool,
    /// The password is in the saved server.
    pub saved: bool,
    pub error: Option<String>,
}

impl IrcApp {
    /// Open the assistant for a session, replacing its NickServ alert.
    pub fn open_nickserv_setup(&mut self, session: SessionId) {
        self.open_nickserv_setup_as(session, None);
    }

    /// Run a NickServ menu item for the active tab's server.
    pub fn nickserv_menu(&mut self, action: NickServAction) {
        let Some(si) = self.active_session_index() else {
            return;
        };
        let s = &mut self.sessions[si];
        let id = s.id;
        let line = match action {
            NickServAction::Register | NickServAction::Identify | NickServAction::Verify => {
                return self.open_nickserv_setup_as(id, Some(action));
            }
            NickServAction::Info => format!("INFO {}", s.current_nick),
            NickServAction::Logout => "LOGOUT".to_string(),
            NickServAction::Help => "HELP".to_string(),
        };
        if !s.registered {
            self.notify(
                crate::model::NoticeKind::Error,
                "Not connected — connect to the server first.",
            );
            return;
        }
        s.send_line(format!("PRIVMSG NickServ :{line}"));
        s.push_log(format!("*** Sent {line} to NickServ"));
        if action == NickServAction::Logout {
            s.nickserv_identified = false;
        }
    }

    /// [`open_nickserv_setup`](Self::open_nickserv_setup) on the side or
    /// step a menu item asked for; `None` picks the likelier side.
    fn open_nickserv_setup_as(&mut self, session: SessionId, start: Option<NickServAction>) {
        // the field, not `session_mut`: `self.ui` is written below
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == session) else {
            return;
        };
        if s.alert
            .as_ref()
            .is_some_and(|a| a.kind == crate::model::AlertKind::NickServ)
        {
            s.alert = None;
        }
        s.nickserv_setup_seen = true;
        let nick = s.current_nick.clone();
        let account = if s.nickserv_account.trim().is_empty() {
            nick.clone()
        } else {
            s.nickserv_account.clone()
        };
        self.ui.nickserv_opened += 1;
        self.ui.nickserv_setup = Some(NickServSetup {
            session,
            opened: self.ui.nickserv_opened,
            channel: s
                .nickserv_pending_joins
                .first()
                .cloned()
                .unwrap_or_default(),
            nick,
            step: if start == Some(NickServAction::Verify) {
                NickServStep::Verify
            } else {
                NickServStep::Form
            },
            register: match start {
                Some(NickServAction::Identify) => false,
                Some(_) => true,
                // a saved password, or NickServ saying the nick is
                // registered, means there's an account to identify to
                None => {
                    s.nickserv_password.is_empty()
                        && s.nickserv_prompt != Some(SetupPrompt::Identify)
                }
            },
            account,
            password: String::new(),
            replies_from: s.nickserv_reply_count,
            checked_upto: s.nickserv_reply_count,
            // Atheme's wording, if it asked for a code earlier
            verify_register: s
                .nickserv_replies
                .iter()
                .any(|r| r.to_lowercase().contains("verify register")),
            saved: false,
            error: None,
        });
    }

    pub fn close_nickserv_setup(&mut self) {
        self.ui.nickserv_setup = None;
    }

    /// Back to the form after a failure.
    pub fn nickserv_setup_back(&mut self) {
        if let Some(setup) = &mut self.ui.nickserv_setup {
            setup.step = NickServStep::Form;
            setup.error = None;
        }
    }

    /// Send `REGISTER` (with `email` when given) or `IDENTIFY`.
    pub fn nickserv_setup_submit(
        &mut self,
        register: bool,
        account: &str,
        password: &str,
        email: &str,
    ) {
        let Some(setup) = &mut self.ui.nickserv_setup else {
            return;
        };
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == setup.session) else {
            setup.error = Some("That server's session is gone.".into());
            return;
        };
        let (account, email) = (account.trim(), email.trim());
        let error = if !s.registered {
            Some("Not connected — connect to the server first.")
        } else if password.is_empty() {
            Some("Enter a password.")
        } else if password.contains(char::is_whitespace) {
            Some("The password can't contain spaces.")
        } else if register && email.contains(char::is_whitespace) {
            Some("That isn't an email address.")
        } else if !register && account.contains(char::is_whitespace) {
            Some("The account name can't contain spaces.")
        } else {
            None
        };
        if let Some(error) = error {
            setup.error = Some(error.into());
            return;
        }
        let line = if register {
            format!("PRIVMSG NickServ :REGISTER {password} {email}")
                .trim_end()
                .to_string()
        } else {
            identify_line(account, &s.current_nick, password)
        };
        s.send_line(line);
        s.push_log(format!(
            "*** Sent {} to NickServ",
            if register { "REGISTER" } else { "IDENTIFY" }
        ));
        setup.register = register;
        setup.account = if register || account.is_empty() {
            s.current_nick.clone()
        } else {
            account.to_string()
        };
        setup.password = password.to_string();
        setup.replies_from = s.nickserv_reply_count;
        setup.checked_upto = s.nickserv_reply_count;
        setup.step = NickServStep::Waiting;
        setup.error = None;
    }

    /// Send the code NickServ emailed, in the form it asked for.
    pub fn nickserv_setup_verify(&mut self, code: &str) {
        let Some(setup) = &mut self.ui.nickserv_setup else {
            return;
        };
        let code = code.trim();
        if code.is_empty() || code.contains(char::is_whitespace) {
            setup.error = Some("Enter the code from the email.".into());
            return;
        }
        let Some(s) = self.sessions.iter_mut().find(|s| s.id == setup.session) else {
            setup.error = Some("That server's session is gone.".into());
            return;
        };
        let line = if setup.verify_register {
            format!("PRIVMSG NickServ :VERIFY REGISTER {} {code}", setup.account)
        } else {
            format!("PRIVMSG NickServ :CONFIRM {code}")
        };
        s.send_line(line);
        s.push_log("*** Sent the verification code to NickServ".into());
        setup.checked_upto = s.nickserv_reply_count;
        setup.error = None;
    }

    /// Save the password without waiting for NickServ to say it worked —
    /// for services whose answers aren't recognised.
    pub fn nickserv_setup_save_anyway(&mut self) {
        self.save_nickserv_password();
        if let Some(setup) = &mut self.ui.nickserv_setup {
            setup.step = NickServStep::Done;
            setup.error = None;
        }
    }

    /// Move the assistant on from what NickServ said since it last looked.
    /// Called every tick; cheap when nothing new arrived.
    pub fn nickserv_setup_progress(&mut self) {
        let Some(setup) = &mut self.ui.nickserv_setup else {
            return;
        };
        if !matches!(setup.step, NickServStep::Waiting | NickServStep::Verify) {
            return;
        }
        let Some(s) = self.sessions.iter().find(|s| s.id == setup.session) else {
            setup.step = NickServStep::Failed;
            setup.error = Some("That server's session is gone.".into());
            return;
        };
        if !s.registered {
            setup.step = NickServStep::Failed;
            setup.error = Some("Disconnected before NickServ answered.".into());
            return;
        }
        let fresh = s.nickserv_reply_count.saturating_sub(setup.checked_upto) as usize;
        if fresh == 0 {
            return;
        }
        setup.checked_upto = s.nickserv_reply_count;
        let replies = &s.nickserv_replies[s.nickserv_replies.len().saturating_sub(fresh)..];
        if replies
            .iter()
            .any(|r| r.to_lowercase().contains("verify register"))
        {
            setup.verify_register = true;
        }
        let ignore = [
            setup.nick.as_str(),
            setup.account.as_str(),
            setup.password.as_str(),
        ];
        let kinds: Vec<(ReplyKind, &String)> = replies
            .iter()
            .map(|r| (classify_reply_ignoring(r, &ignore), r))
            .collect();
        let first = |k: ReplyKind| {
            kinds
                .iter()
                .find(|(kind, _)| *kind == k)
                .map(|(_, r)| (*r).clone())
        };
        let (verify, success, failure) = (
            first(ReplyKind::NeedsVerification),
            first(ReplyKind::Success),
            first(ReplyKind::Failure),
        );
        let mut save = false;
        match setup.step {
            NickServStep::Waiting if verify.is_some() => {
                // the account exists now; only the email isn't confirmed
                setup.step = NickServStep::Verify;
                save = true;
            }
            NickServStep::Waiting | NickServStep::Verify if success.is_some() => {
                setup.step = NickServStep::Done;
                setup.error = None;
                save = true;
            }
            NickServStep::Waiting if failure.is_some() => {
                setup.step = NickServStep::Failed;
                setup.error = failure;
            }
            NickServStep::Verify if failure.is_some() => setup.error = failure,
            _ => {}
        }
        if save {
            self.save_nickserv_password();
        }
    }

    /// Put the assistant's password into the saved server for its session
    /// — adding one for a server connected to without a saved entry — and
    /// into the live session.
    fn save_nickserv_password(&mut self) {
        let Some(setup) = &self.ui.nickserv_setup else {
            return;
        };
        if setup.saved || setup.password.is_empty() {
            return;
        }
        let (password, account) = (setup.password.clone(), setup.account.clone());
        let Some(si) = self.session_index(setup.session) else {
            return;
        };
        let s = &self.sessions[si];
        let idx = match self.servers.iter().position(|e| {
            e.host.trim() == s.host.trim() && e.port.trim() == s.port.trim() && e.tls == s.tls
        }) {
            Some(i) => i,
            None => {
                self.servers.push(ServerEntry {
                    name: self.session_label(si).to_string(),
                    host: s.host.clone(),
                    port: s.port.clone(),
                    tls: s.tls,
                    require_valid_cert: s.require_valid_cert,
                    override_identity: false,
                    nick: self.nick.clone(),
                    username: self.username.clone(),
                    realname: self.realname.clone(),
                    ..ServerEntry::default()
                });
                self.servers.len() - 1
            }
        };
        let entry = &mut self.servers[idx];
        entry.nickserv_password.clone_from(&password);
        entry.nickserv_account.clone_from(&account);
        let name = if entry.name.trim().is_empty() {
            entry.host.clone()
        } else {
            entry.name.clone()
        };
        let s = &mut self.sessions[si];
        s.nickserv_password = password;
        s.nickserv_account = account;
        if let Some(setup) = &mut self.ui.nickserv_setup {
            setup.saved = true;
        }
        self.save_settings_quiet();
        self.notify(
            crate::model::NoticeKind::Info,
            format!("NickServ password saved for {name}"),
        );
    }
}
