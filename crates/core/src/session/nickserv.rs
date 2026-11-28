//! NickServ: identifying with the saved password once registered, holding
//! channel joins until that's done (a `+R` channel refuses an
//! unidentified nick with `477`), and recognising what NickServ answers.
//!
//! Services aren't part of any RFC; the wording recognised here is that of
//! Atheme and Anope, which run nearly every network's NickServ.

use std::time::{Duration, Instant};

use crate::model::{AlertKind, Global};

use super::ServerSession;

/// How long joins wait for NickServ to confirm identification before going
/// ahead anyway.
pub const IDENTIFY_HOLD: Duration = Duration::from_secs(8);

/// How the alert for NickServ's greeting starts.
const GREETING_ALERT: &str = "NickServ is here — register ";

/// NickServ replies kept per session, for the setup assistant.
const MAX_REPLIES: usize = 50;

/// What a NickServ notice says about the request just made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReplyKind {
    /// Identified, logged in, or the nick is now registered.
    Success,
    /// Registered, but a code sent by email has to be confirmed first.
    NeedsVerification,
    /// The request was refused.
    Failure,
    /// Anything else (help text, informational lines).
    Other,
}

/// What an unprompted NickServ notice asks of a nick that isn't identified.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupPrompt {
    /// The services greeting ("Welcome to …, we provide services to enable
    /// the registration of nicknames"): the nick could be registered.
    Register,
    /// "This nickname is registered and protected": identify to it.
    Identify,
}

/// Does this NickServ notice (mIRC codes already stripped) invite
/// registering or identifying? The greeting is told apart first: it may
/// mention IDENTIFY for those already registered.
pub fn setup_prompt(text: &str) -> Option<SetupPrompt> {
    let t = text.to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    if t.contains("welcome to") && has(&["registration", "register", "nickserv"]) {
        return Some(SetupPrompt::Register);
    }
    if has(&[
        "nickname is registered",
        "nick is registered",
        "is registered and protected",
        "is owned by someone else",
        "identify via",
        "msg nickserv identify",
        "if this is your nick",
        "if it is your nick",
    ]) {
        return Some(SetupPrompt::Identify);
    }
    None
}

/// Classify one NickServ notice (mIRC codes already stripped).
pub fn classify_reply(text: &str) -> ReplyKind {
    classify_reply_ignoring(text, &[])
}

/// [`classify_reply`], reading past `ignore` — our nick, the account and
/// the password, which NickServ echoes back. A nick like `Wrong` or a
/// password like `cannotguess` would otherwise turn "You are now
/// identified for Wrong." into a refusal.
///
/// Only whole words are passed over, and the unambiguous confirmations are
/// matched against the reply as sent: a password like `now` must not take
/// the "now" out of "is now registered".
pub fn classify_reply_ignoring(text: &str, ignore: &[&str]) -> ReplyKind {
    let raw = text.to_lowercase();
    let ignore: Vec<String> = ignore
        .iter()
        .map(|w| w.trim().to_lowercase())
        .filter(|w| !w.is_empty())
        .collect();
    let t = raw
        .split_whitespace()
        .filter(|word| {
            let bare = word.trim_matches(|c: char| ".,:;!?\"'()[]<>".contains(c));
            !ignore.iter().any(|i| i == bare || i == word)
        })
        .collect::<Vec<_>>()
        .join(" ");
    let has = |words: &[&str]| words.iter().any(|w| t.contains(w));
    // a refusal outright, even of a code ("Invalid passcode …"), which
    // the verification wording below would otherwise claim
    if has(&["invalid", "incorrect", "wrong", "failed", "has expired"]) {
        return ReplyKind::Failure;
    }
    if has(&[
        "verify register",
        "confirm <",
        "confirm your",
        "activation",
        "passcode",
        "verification code",
        "to complete registration",
        "complete your registration",
    ]) {
        return ReplyKind::NeedsVerification;
    }
    // unambiguous confirmations first: these never appear in a refusal
    if [
        "you are now identified",
        "you are already identified",
        "you are already logged in",
        "password accepted",
        "you are now logged in",
        "you are now recognized",
        "is now registered",
        "registered under your",
        "has now been verified",
        "is now verified",
    ]
    .iter()
    .any(|w| raw.contains(w))
    {
        return ReplyKind::Success;
    }
    if has(&[
        "invalid",
        "incorrect",
        "already registered",
        "is not registered",
        "isn't registered",
        "not a registered",
        "denied",
        "too short",
        "too weak",
        "too long",
        "failed",
        "you must",
        "must be",
        "unknown command",
        "cannot",
        "can't",
        "not allowed",
        "insufficient",
        "please wait",
        "try again",
        "has expired",
        "wrong",
    ]) {
        return ReplyKind::Failure;
    }
    // looser wording, only once it's clear nothing was refused
    if has(&[
        "has been registered",
        "has been verified",
        "has been confirmed",
        "is now confirmed",
        "have been confirmed",
    ]) || (t.starts_with("nickname ") && t.contains(" registered"))
    {
        return ReplyKind::Success;
    }
    ReplyKind::Other
}

/// The `IDENTIFY` line for `password`, naming the account only when it
/// isn't the nick we're using — the one-argument form is the one every
/// services package understands.
pub fn identify_line(account: &str, current_nick: &str, password: &str) -> String {
    let account = account.trim();
    if account.is_empty() || account.eq_ignore_ascii_case(current_nick) {
        format!("PRIVMSG NickServ :IDENTIFY {password}")
    } else {
        format!("PRIVMSG NickServ :IDENTIFY {account} {password}")
    }
}

impl ServerSession {
    /// At `001`: identify with the saved password and hold `targets` until
    /// NickServ confirms it. Returns the channels to join right away —
    /// all of them when there's nothing to identify with.
    pub(super) fn identify_on_welcome(&mut self, targets: Vec<String>) -> Vec<String> {
        // already logged in (SASL) — or nothing to identify with
        if self.nickserv_password.is_empty() || self.nickserv_identified {
            return targets;
        }
        if self.tls_unverified {
            // like the server password: never sent over a link whose
            // certificate didn't verify
            self.push_log(
                "[nickserv] Not identifying: the TLS certificate wasn't verified, so the NickServ password was withheld".into(),
            );
            return targets;
        }
        let line = identify_line(
            self.identify_account(),
            &self.current_nick,
            &self.nickserv_password,
        );
        self.send_line(line);
        self.push_log("*** Identifying with NickServ…".into());
        // held even with nothing to join yet: a channel joined by hand
        // meanwhile that answers 477 waits for the confirmation too,
        // instead of raising the setup alert
        self.queue_after_identify(&targets);
        self.nickserv_hold_until = Some(Instant::now() + IDENTIFY_HOLD);
        Vec::new()
    }

    /// The account the saved password belongs to: the configured one, else
    /// the nick we asked for — not a fallback (`kestrel_`) the server gave
    /// us because that nick was taken.
    fn identify_account(&self) -> &str {
        if self.nickserv_account.trim().is_empty() {
            &self.original_nick
        } else {
            &self.nickserv_account
        }
    }

    /// Remember channels to JOIN once identified (deduplicated).
    pub(crate) fn queue_after_identify(&mut self, channels: &[String]) {
        for c in channels {
            if !self.nickserv_pending_joins.iter().any(|p| self.ci_eq(p, c)) {
                self.nickserv_pending_joins.push(c.clone());
            }
        }
    }

    /// A NickServ notice arrived (or `900`, which reads the same).
    pub(super) fn note_nickserv_reply(&mut self, text: &str, g: &mut Global) {
        let text = crate::format::strip_mirc_codes(text);
        let kind = classify_reply_ignoring(
            &text,
            &[
                &self.current_nick,
                self.identify_account(),
                &self.nickserv_password,
            ],
        );
        let prompt = setup_prompt(&text);
        self.nickserv_replies.push(text);
        self.nickserv_reply_count += 1;
        if self.nickserv_replies.len() > MAX_REPLIES {
            self.nickserv_replies.remove(0);
        }
        if let (Some(prompt), ReplyKind::Other | ReplyKind::Failure) = (prompt, kind) {
            self.offer_setup(prompt);
        }
        match kind {
            ReplyKind::Success => self.mark_identified(g),
            // only while waiting on the automatic IDENTIFY: then it's the
            // saved password NickServ just turned down
            ReplyKind::Failure if self.nickserv_hold_until.is_some() => {
                self.nickserv_hold_until = None;
                self.raise_alert(
                    AlertKind::NickServ,
                    "NickServ didn't accept the saved password".into(),
                );
                self.join_pending(g);
            }
            _ => {}
        }
    }

    /// NickServ greeted us or said our nick is registered: offer the setup
    /// assistant — once per connection, unless an Identify follows the
    /// greeting's Register — when nothing would identify on its own. What
    /// was said is kept even when no alert goes up, so the assistant opens
    /// on the right side.
    fn offer_setup(&mut self, prompt: SetupPrompt) {
        if self.nickserv_identified
            || !self.nickserv_password.is_empty()
            || self.nickserv_hold_until.is_some()
        {
            return;
        }
        let had = self.nickserv_prompt;
        if had == Some(SetupPrompt::Identify) || had == Some(prompt) {
            return;
        }
        self.nickserv_prompt = Some(prompt);
        // the user has the assistant already; and another NickServ alert
        // (a 477 naming its channel) stays, unless it's our own greeting's
        // (matched without the nick, which may have changed since)
        if self.nickserv_setup_seen
            || self.alert.as_ref().is_some_and(|a| {
                a.kind == AlertKind::NickServ && !a.text.starts_with(GREETING_ALERT)
            })
        {
            return;
        }
        let text = Self::prompt_text(prompt, &self.current_nick);
        self.raise_alert(AlertKind::NickServ, text);
    }

    fn prompt_text(prompt: SetupPrompt, nick: &str) -> String {
        match prompt {
            SetupPrompt::Register => {
                format!("{GREETING_ALERT}{nick} so nobody else can use it")
            }
            SetupPrompt::Identify => format!("{nick} is registered — identify with NickServ"),
        }
    }

    /// Services confirmed we're identified: JOIN whatever was waiting.
    pub(crate) fn mark_identified(&mut self, g: &mut Global) {
        self.nickserv_identified = true;
        self.nickserv_hold_until = None;
        if self
            .alert
            .as_ref()
            .is_some_and(|a| a.kind == AlertKind::NickServ)
        {
            self.alert = None;
        }
        self.join_pending(g);
    }

    fn join_pending(&mut self, g: &mut Global) {
        let pending = std::mem::take(&mut self.nickserv_pending_joins);
        if !pending.is_empty() && self.registered {
            self.rejoin_channels(&pending, g);
        }
    }

    /// The server refused to let us into `chan` without a registered nick
    /// (`477`). Retried once identified; while the automatic IDENTIFY is
    /// still in flight that's all, otherwise the user is asked to set
    /// NickServ up.
    pub(super) fn needs_registered_nick(&mut self, chan: &str) {
        self.queue_after_identify(&[chan.to_string()]);
        if self.nickserv_hold_until.is_some() {
            self.push_channel_or_log(
                chan,
                format!(
                    "*** {chan} needs a registered nick — joining again once NickServ confirms"
                ),
            );
            return;
        }
        let text = if self.nickserv_password.is_empty() {
            format!("Cannot join {chan} — it needs a registered nick")
        } else {
            format!("Cannot join {chan} — not identified with NickServ")
        };
        self.raise_alert(AlertKind::NickServ, text);
    }

    fn push_channel_or_log(&mut self, chan: &str, line: String) {
        match self.channel_mut(chan) {
            Some(ch) => ch.push_line(line),
            None => self.push_log(line),
        }
    }

    /// Joins held for identification go ahead once [`IDENTIFY_HOLD`] has
    /// passed without a confirmation. Returns how long until that's due.
    pub(crate) fn tick_nickserv(&mut self, now: Instant, g: &mut Global) -> Option<Duration> {
        let at = self.nickserv_hold_until?;
        if now < at {
            return Some(at - now);
        }
        self.nickserv_hold_until = None;
        if self.registered && !self.nickserv_pending_joins.is_empty() {
            self.push_log("*** NickServ hasn't confirmed identification — joining anyway".into());
            self.join_pending(g);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atheme_and_anope_replies_are_recognised() {
        for ok in [
            "You are now identified for kestrel.",
            "Password accepted - you are now recognized.",
            "You are now logged in as kestrel",
            "kestrel is now registered to k@example.com, with the password hunter2.",
            "Nickname kestrel registered under your user@host-mask: ~k@host",
            "Nickname kestrel registered.",
            "kestrel has now been verified.",
        ] {
            assert_eq!(classify_reply(ok), ReplyKind::Success, "{ok}");
        }
        for bad in [
            "Invalid password for kestrel.",
            "Password incorrect.",
            "kestrel is already registered.",
            "Nick kestrel isn't registered.",
            "You must have been using this nick for at least 30 seconds to register.",
            "Please wait 60 seconds and try again.",
            "Insufficient parameters for REGISTER.",
        ] {
            assert_eq!(classify_reply(bad), ReplyKind::Failure, "{bad}");
        }
        for verify in [
            "An email containing nickname activation instructions has been sent to k@example.com.",
            "A passcode has been sent to k@example.com, please type /msg NickServ CONFIRM <passcode> to confirm your email address.",
            "To complete registration, type /msg NickServ VERIFY REGISTER kestrel <code>",
        ] {
            assert_eq!(classify_reply(verify), ReplyKind::NeedsVerification, "{verify}");
        }
        assert_eq!(
            classify_reply("Nickname kestrel is already registered."),
            ReplyKind::Failure
        );
        assert_eq!(
            classify_reply(
                "Invalid passcode has been entered, please check the e-mail again, and retry."
            ),
            ReplyKind::Failure
        );
        assert_eq!(
            classify_reply("This nickname is registered and protected."),
            ReplyKind::Other
        );
    }

    #[test]
    fn greetings_and_registered_nick_notices_prompt_setup() {
        assert_eq!(
            setup_prompt(
                "Welcome to CoreIRC, miky2020! Here on CoreIRC, we provide services to enable the registration of nicknames and channels! For details, type /msg NickServ help and /msg ChanServ help."
            ),
            Some(SetupPrompt::Register)
        );
        for identify in [
            "This nickname is registered and protected. If it is your nick, type /msg NickServ IDENTIFY password.",
            "This nickname is registered. Please choose a different nickname, or identify via /msg NickServ identify <password>.",
        ] {
            assert_eq!(setup_prompt(identify), Some(SetupPrompt::Identify), "{identify}");
        }
        for other in [
            "You are now identified for kestrel.",
            "***** NickServ Help *****",
            "Invalid password for kestrel.",
        ] {
            assert_eq!(setup_prompt(other), None, "{other}");
        }
    }

    #[test]
    fn our_own_words_in_a_reply_dont_decide_it() {
        assert_eq!(
            classify_reply_ignoring("You are now identified for Wrong.", &["Wrong"]),
            ReplyKind::Success
        );
        assert_eq!(
            classify_reply_ignoring(
                "kestrel is now registered to k@example.com, with the password cannotguess.",
                &["kestrel", "cannotguess"]
            ),
            ReplyKind::Success
        );
        assert_eq!(
            classify_reply_ignoring("Wrong is registered. Please identify.", &["Wrong"]),
            ReplyKind::Other
        );
        // a password that is a word of the reply, or holds a keyword
        assert_eq!(
            classify_reply_ignoring(
                "k is now registered to k@example.com, with the password now.",
                &["k", "now"]
            ),
            ReplyKind::Success
        );
        assert_eq!(
            classify_reply_ignoring(
                "k is now registered to k@example.com, with the password passcode1.",
                &["k", "passcode1"]
            ),
            ReplyKind::Success
        );
        assert_eq!(
            classify_reply_ignoring("Invalid password for va.", &["va"]),
            ReplyKind::Failure
        );
    }

    #[test]
    fn identify_names_the_account_only_when_it_differs() {
        assert_eq!(
            identify_line("", "kestrel", "pw"),
            "PRIVMSG NickServ :IDENTIFY pw"
        );
        assert_eq!(
            identify_line("Kestrel", "kestrel", "pw"),
            "PRIVMSG NickServ :IDENTIFY pw"
        );
        assert_eq!(
            identify_line("kestrel", "kestrel_", "pw"),
            "PRIVMSG NickServ :IDENTIFY kestrel pw"
        );
    }
}
