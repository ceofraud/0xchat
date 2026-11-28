//! Round-trip lag: a `PING` with our own token every [`LAG_PROBE_EVERY`]
//! while registered, timed until its `PONG` comes back. The reply is
//! consumed, never logged — this is plumbing, like the socket thread's
//! idle keepalive, not something the user asked to see.

use std::time::{Duration, Instant};

use super::ServerSession;

/// How often a registered session measures its lag.
pub(crate) const LAG_PROBE_EVERY: Duration = Duration::from_secs(30);

/// The token on our lag `PING`, matched on the `PONG` that answers it.
/// Distinct from the socket thread's keepalive token, whose `PONG` never
/// reaches the session.
pub(crate) const LAG_TOKEN: &str = "0xchat-lag";

impl ServerSession {
    /// Send a lag probe if one is due, returning how long until the next
    /// one is (for the frontend's wakeup). `None` when not registered.
    pub(crate) fn tick_lag(&mut self, now: Instant) -> Option<Duration> {
        if !self.registered {
            return None;
        }
        let due = *self.lag_next_probe.get_or_insert(now);
        if now < due {
            return Some(due - now);
        }
        // An unanswered probe is still timing: `lag_at` reports it growing.
        // Sending another would restart the clock on a link that's slow.
        if self.lag_probe_sent.is_none() {
            self.send_raw(format!("PING :{LAG_TOKEN}\r\n"));
            self.lag_probe_sent = Some(now);
        }
        self.lag_next_probe = Some(now + LAG_PROBE_EVERY);
        Some(LAG_PROBE_EVERY)
    }

    /// Consume the `PONG` answering our probe. Returns `false` for any
    /// other `PONG` (a user's `/ping`), which the caller logs as usual.
    pub(crate) fn take_lag_pong(&mut self, token: Option<&str>, now: Instant) -> bool {
        if token != Some(LAG_TOKEN) {
            return false;
        }
        if let Some(sent) = self.lag_probe_sent.take() {
            self.lag = Some(now.saturating_duration_since(sent));
        }
        true
    }

    /// The lag to show at `now`: the last measurement, or how long the
    /// probe in flight has gone unanswered if that is already worse — a
    /// stalling link should read as lagging before its reply arrives.
    pub fn lag_at(&self, now: Instant) -> Option<Duration> {
        let waiting = self
            .lag_probe_sent
            .map(|sent| now.saturating_duration_since(sent));
        match (self.lag, waiting) {
            (Some(l), Some(w)) => Some(l.max(w)),
            (l, w) => l.or(w.filter(|w| *w >= Duration::from_secs(1))),
        }
    }

    /// Forget every measurement: the next registration starts fresh.
    pub(crate) fn reset_lag(&mut self) {
        self.lag = None;
        self.lag_probe_sent = None;
        self.lag_next_probe = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::IrcApp;

    #[test]
    fn probe_is_sent_once_registered_and_timed_by_its_pong() {
        let mut app = IrcApp::for_test();
        let s = &mut app.sessions[0];
        let t0 = Instant::now();
        assert_eq!(s.tick_lag(t0), None, "no probe before registration");
        s.registered = true;
        assert_eq!(s.tick_lag(t0), Some(LAG_PROBE_EVERY));
        assert_eq!(s.lag_probe_sent, Some(t0));
        let t1 = t0 + Duration::from_millis(42);
        assert!(s.take_lag_pong(Some(LAG_TOKEN), t1));
        assert_eq!(s.lag, Some(Duration::from_millis(42)));
        assert_eq!(s.lag_at(t1), Some(Duration::from_millis(42)));
    }

    #[test]
    fn other_pongs_are_left_for_the_transcript() {
        let mut app = IrcApp::for_test();
        let s = &mut app.sessions[0];
        assert!(!s.take_lag_pong(Some("irc.test"), Instant::now()));
        assert!(!s.take_lag_pong(None, Instant::now()));
    }

    #[test]
    fn an_unanswered_probe_reads_as_growing_lag() {
        let mut app = IrcApp::for_test();
        let s = &mut app.sessions[0];
        s.registered = true;
        let t0 = Instant::now();
        s.tick_lag(t0);
        assert_eq!(s.lag_at(t0 + Duration::from_millis(300)), None);
        assert_eq!(
            s.lag_at(t0 + Duration::from_secs(4)),
            Some(Duration::from_secs(4))
        );
        // the next due tick doesn't restart the clock on the slow probe
        s.tick_lag(t0 + LAG_PROBE_EVERY);
        assert_eq!(s.lag_probe_sent, Some(t0));
    }

    #[test]
    fn our_pong_is_not_logged() {
        let mut app = IrcApp::for_test();
        app.sessions[0].registered = true;
        app.sessions[0].lag_probe_sent = Some(Instant::now());
        let before = app.sessions[0].log.len();
        app.route_line(&format!(":irc.test PONG irc.test :{LAG_TOKEN}"));
        assert_eq!(app.sessions[0].log.len(), before);
        assert!(app.sessions[0].lag.is_some());
        app.route_line(":irc.test PONG irc.test :hello");
        assert_eq!(app.sessions[0].log.len(), before + 1);
    }
}
