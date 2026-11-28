//! Per-frame/per-tick maintenance shared by every frontend: draining
//! connection and DCC events, marking the active tab read, firing
//! auto-reconnect timers, and flushing a debounced window-geometry save.
//! Everything GUI-framework-specific (reading the window's actual
//! geometry, laying out panels, resolving the OS theme) stays in each
//! frontend and calls [`IrcApp::tick`] once per frame/update before
//! rendering.

use std::time::{Duration, Instant};

use crate::dcc::DccAppEvent;
use crate::model::Tab;

use super::IrcApp;

/// How long the main window's geometry must sit unchanged before it's
/// written to `config.json` — avoids rewriting on every frame while the
/// user is dragging/resizing. The frontend reads the window's actual
/// geometry and sets `window`/`window_save_due`; `tick` only flushes the
/// debounce once it's due.
pub const WINDOW_SAVE_DEBOUNCE: Duration = Duration::from_millis(700);
/// Coalesce bursts of channel traffic into one durable-history write.
/// Every write replaces the whole file, up to 200 channels of scrollback,
/// so this is what a busy client's disk traffic scales with. A normal exit
/// flushes regardless (`flush_channel_history`); only a killed process
/// can lose up to this much.
pub const HISTORY_SAVE_DEBOUNCE: Duration = Duration::from_secs(5);
/// Failed persistence is retried on a deadline, even when the frontend is idle.
pub const SAVE_RETRY_DELAY: Duration = Duration::from_secs(5);
/// How long the XDCC catalogue may sit unsaved. A bot re-announcing its
/// catalogue changes the store every second, so this is in effect how
/// often a busy client rewrites the file — up to 200,000 packs, copied on
/// the UI thread first. A normal exit flushes regardless
/// (`flush_xdcc_packs`); a killed process loses at most this much, and
/// live announcements rebuild it.
pub const XDCC_SAVE_DEBOUNCE: Duration = Duration::from_secs(120);
/// How often the XDCC catalogue is checked for packs past the cleanup
/// window. Coarse on purpose: that window is hours at the least.
pub const XDCC_CLEANUP_INTERVAL: Duration = Duration::from_secs(600);
/// Coalesce bursts of `config.json` changes into one write.
///
/// Joining a channel used to read, parse, re-serialise and **fsync** the
/// whole settings file, once per JOIN and once per PART — reconnecting to
/// a network with twenty auto-join channels did that twenty times. The
/// exit path saves unconditionally, so a pending write is never lost.
pub const SETTINGS_SAVE_DEBOUNCE: Duration = Duration::from_millis(700);

/// What the frontend should do after a [`IrcApp::tick`] call.
#[derive(Default, Debug, Clone, Copy)]
pub struct TickHints {
    /// If set, the frontend should wake its event loop again by this
    /// deadline even with no further input (e.g. egui's
    /// `ctx.request_repaint_after(d)`) — the soonest of any pending
    /// engine-internal deadline: a debounced window-geometry save, or an
    /// armed auto-reconnect backoff, so a `Waker`-only frontend doesn't
    /// stall until unrelated input arrives.
    pub repaint_after: Option<Duration>,
    /// A background channel mentioned the user's nick. Frontends should
    /// map this to their platform's non-intrusive attention mechanism once.
    pub request_user_attention: bool,
}

impl TickHints {
    /// Narrow `repaint_after` to at most `d`. `tick` calls this once per
    /// pending deadline it finds still armed, so the frontend always wakes
    /// for the nearest one rather than only the last one checked.
    fn wake_in(&mut self, d: Duration) {
        self.repaint_after = Some(match self.repaint_after {
            Some(existing) => existing.min(d),
            None => d,
        });
    }
}

impl IrcApp {
    /// Run one tick of shared, GUI-framework-agnostic maintenance: flush a
    /// due window-geometry save, drain queued connection and DCC events,
    /// mark the active tab read, fire any elapsed auto-reconnect timers,
    /// and fall back to the Connect tab if the active one is no longer
    /// valid. Call this once per frame/update, before rendering.
    pub fn tick(&mut self) -> TickHints {
        self.tick_at(Instant::now())
    }

    /// Tick with an explicit monotonic time for deterministic deadline tests.
    pub fn tick_at(&mut self, now: Instant) -> TickHints {
        let mut hints = TickHints::default();
        self.poll_persistence(now);

        if let Some(due) = self.ui.window_save_due {
            if now >= due {
                self.ui.window_save_due = None;
                self.save_settings_quiet();
            } else {
                hints.repaint_after = Some(due - now);
            }
        }

        if self.drain_events() {
            hints.wake_in(Duration::ZERO);
        }

        hints.request_user_attention = std::mem::take(&mut self.attention_pending);

        // a session changed something persisted (joined or parted a channel)
        if std::mem::take(&mut self.settings_dirty) && self.settings_save_due.is_none() {
            self.settings_save_due = Some(now + SETTINGS_SAVE_DEBOUNCE);
        }
        if let Some(due) = self.settings_save_due {
            if now >= due {
                self.settings_save_due = None;
                self.save_settings_quiet();
            } else {
                let remaining = due - now;
                hints.wake_in(remaining);
            }
        }

        self.snapshot_channel_history(now);
        // history captured while a channel/server is being closed isn't
        // visible to snapshot_channel_history, but still needs the same
        // normal debounce and durable write
        if self.ui.save_channel_history
            && self.channel_history.is_dirty()
            && self.history_save_due.is_none()
            && !self.history_queued()
        {
            self.history_save_due = Some(now + HISTORY_SAVE_DEBOUNCE);
        }
        if let Some(due) = self.history_save_due {
            if now >= due {
                self.history_save_due = None;
                self.queue_history();
            } else {
                let remaining = due - now;
                hints.wake_in(remaining);
            }
        }

        // DCC events: chat lines, transfer completions, new offers
        for ev in self.dcc.drain() {
            match ev {
                DccAppEvent::ChatLine | DccAppEvent::ChatClosed => {}
                DccAppEvent::Send(ctc) => {
                    if let Some(s) = self.session_mut(ctc.session) {
                        s.send_raw(ctc.raw);
                    }
                }
                DccAppEvent::OfferArrived => {
                    if self.dcc.auto_accept {
                        // accept every pending offer that is safe to take
                        // unattended; the rest wait for the user
                        while let Some(id) = self
                            .dcc
                            .pending_offers
                            .iter()
                            .find(|o| o.auto_acceptable())
                            .map(|o| o.id)
                        {
                            let before = self.dcc.pending_offers.len();
                            self.accept_dcc_offer(id);
                            if self.dcc.pending_offers.len() == before {
                                self.push_server_line(
                                    "[dcc] could not auto-accept offer; check transfer capacity"
                                        .into(),
                                );
                                break;
                            }
                        }
                        if !self.dcc.pending_offers.is_empty() {
                            self.ui.dcc_open = true;
                        }
                    } else {
                        // surface on the always-visible Transfers footer
                        // row rather than stealing focus mid-conversation
                        self.ui.dcc_open = true;
                    }
                }
                DccAppEvent::TransferDone {
                    session,
                    peer,
                    text,
                } => {
                    if let Some(s) = self.session_mut(session) {
                        // mirror into the peer's DM tab if already open
                        // (e.g. an XDCC pack via the Browser), so the
                        // outcome lands next to the request that triggered it
                        if let Some(dm) = s.dm_index(&peer) {
                            s.dms[dm].push_line(text);
                        } else {
                            s.push_log(text);
                        }
                    }
                }
            }
        }

        // completed downloads queue immediately; failed writes retry on a deadline
        if self.dcc.track_downloads && self.dcc.download_history.is_dirty() {
            if self.download_history_save_due.is_none_or(|due| now >= due) {
                self.download_history_save_due = None;
                self.queue_downloads();
            }
            if let Some(due) = self.download_history_save_due {
                hints.wake_in(due.saturating_duration_since(now));
            }
        }

        // XDCC catalogue: drop packs past the cleanup window — at once when
        // the setting changed, else on its interval — then save it debounced
        let retention = self.xdcc_retention_secs();
        if retention.is_none() {
            self.xdcc_cleanup_due = None;
        } else if retention != self.xdcc_cleanup_applied
            || self.xdcc_cleanup_due.is_none_or(|due| now >= due)
        {
            self.expire_xdcc_packs();
            self.xdcc_cleanup_due = Some(now + XDCC_CLEANUP_INTERVAL);
        }
        self.xdcc_cleanup_applied = retention;
        if let Some(due) = self.xdcc_cleanup_due {
            hints.wake_in(due.saturating_duration_since(now));
        }
        if self.ui.save_xdcc_packs
            && self.xdcc.is_dirty()
            && self.xdcc_save_due.is_none()
            && !self.xdcc_queued()
        {
            self.xdcc_save_due = Some(now + XDCC_SAVE_DEBOUNCE);
        }
        if let Some(due) = self.xdcc_save_due {
            if now >= due {
                self.xdcc_save_due = None;
                self.queue_xdcc_packs();
            } else {
                hints.wake_in(due - now);
            }
        }

        // the active tab is always considered read: unread indicators only
        // apply to background tabs. mark_read latches ui.unread_mark
        // before marking anything — the only place that still can, since
        // this runs every frame
        let active_tab = self.ui.active;
        self.mark_read(&active_tab);

        // auto-reconnect backoff: one per session, each fires its own
        // do_connect once its delay elapses (same session, transcript, tabs)
        for si in 0..self.sessions.len() {
            if self.sessions[si].reconnect_pending {
                if let Some(at) = self.sessions[si].reconnect_at {
                    let deadline = at + self.sessions[si].reconnect_delay;
                    if now >= deadline {
                        self.sessions[si].reconnect_pending = false;
                        // split-borrowed rather than cloned: do_connect
                        // only reads the map, and cloning every remembered
                        // channel per server was waste on a path that can
                        // fire repeatedly during a flapping connection
                        let Self {
                            sessions,
                            remembered_channels,
                            waker,
                            ui,
                            ..
                        } = self;
                        sessions[si].do_connect(waker, remembered_channels, ui.auto_rejoin);
                    } else {
                        let remaining = deadline - now;
                        hints.wake_in(remaining);
                    }
                }
            }
        }

        // LIST connect-delay retry: resend LIST on its own once the
        // deadline passes, so the user doesn't have to notice and retry
        for si in 0..self.sessions.len() {
            if let Some(at) = self.sessions[si].list_retry_at {
                if now >= at {
                    self.sessions[si].list_retry_at = None;
                    if self.sessions[si].connected {
                        self.sessions[si].channel_list.clear();
                        self.sessions[si].channel_list_revision += 1;
                        self.sessions[si].channel_list_complete = false;
                        self.sessions[si].send_line("LIST".into());
                    }
                } else {
                    let remaining = at - now;
                    hints.wake_in(remaining);
                }
            }
        }

        // NickServ: joins held for identification go ahead once overdue,
        // and the setup assistant follows what NickServ answered
        {
            let (sessions, mut g) = self.global_mut();
            for s in sessions.iter_mut() {
                if let Some(next) = s.tick_nickserv(now, &mut g) {
                    hints.wake_in(next);
                }
            }
        }
        self.nickserv_setup_progress();

        // lag probes: one PING per registered session every half minute
        for s in &mut self.sessions {
            if let Some(next) = s.tick_lag(now) {
                hints.wake_in(next);
            }
        }

        // if the active tab's session is gone (or down without a
        // reconnect in flight), fall back to the Servers tab
        if !self.active_tab_valid() {
            self.ui.active = Tab::Connect;
        }

        hints
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn traffic_does_not_postpone_history_deadline() {
        let mut app = IrcApp::for_test();
        app.ensure_channel("#busy", "tester");
        let start = Instant::now();
        app.route_line(":peer!u@h PRIVMSG #busy :first");
        app.snapshot_channel_history(start);
        let deadline = app.history_save_due.unwrap();
        for i in 1..20 {
            app.route_line(":peer!u@h PRIVMSG #busy :more");
            app.snapshot_channel_history(start + Duration::from_millis(i * 100));
            assert_eq!(app.history_save_due, Some(deadline));
        }
        assert_eq!(deadline, start + HISTORY_SAVE_DEBOUNCE);
    }

    fn announce(app: &mut IrcApp, pack: u32, at: u64) {
        app.xdcc.sources.insert(("srv".into(), "#chan".into()));
        app.xdcc.observe_at(
            "srv",
            "Net",
            "#chan",
            "bot",
            &format!("#{pack} 0x [1G] f{pack}.mkv"),
            at,
        );
    }

    /// A changed catalogue is saved on a debounce that further traffic
    /// doesn't push out — never while saving is off.
    #[test]
    fn a_changed_xdcc_catalogue_arms_one_save_deadline() {
        let mut app = IrcApp::for_test();
        let now = Instant::now();
        announce(&mut app, 1, crate::transcript::now_secs() as u64);
        app.tick_at(now);
        assert_eq!(app.xdcc_save_due, None, "saving is off");

        app.ui.save_xdcc_packs = true;
        app.tick_at(now);
        assert_eq!(app.xdcc_save_due, Some(now + XDCC_SAVE_DEBOUNCE));
        announce(&mut app, 2, crate::transcript::now_secs() as u64);
        app.tick_at(now + Duration::from_secs(1));
        assert_eq!(app.xdcc_save_due, Some(now + XDCC_SAVE_DEBOUNCE));
    }

    /// Turning the cleanup on (or changing its window) applies on the next
    /// tick, not at the next scheduled check.
    #[test]
    fn a_changed_cleanup_setting_expires_packs_at_once() {
        let mut app = IrcApp::for_test();
        let now_secs = crate::transcript::now_secs() as u64;
        announce(&mut app, 1, now_secs - 3 * 86_400);
        announce(&mut app, 2, now_secs);
        let now = Instant::now();
        app.tick_at(now);
        assert_eq!(app.xdcc.packs.len(), 2, "cleanup is off");

        app.ui.xdcc_cleanup = true;
        app.ui.xdcc_cleanup_after = 7;
        app.ui.xdcc_cleanup_unit = crate::config::RetentionUnit::Days;
        app.tick_at(now);
        assert_eq!(app.xdcc.packs.len(), 2, "both seen within a week");
        assert_eq!(app.xdcc_cleanup_due, Some(now + XDCC_CLEANUP_INTERVAL));

        app.ui.xdcc_cleanup_after = 2;
        app.tick_at(now + Duration::from_secs(1));
        assert_eq!(app.xdcc.packs.len(), 1);
        assert_eq!(app.xdcc.packs[0].pack, 2);
    }

    #[test]
    fn idle_tick_schedules_the_pending_deadline() {
        let mut app = IrcApp::for_test();
        let now = Instant::now();
        app.settings_save_due = Some(now + Duration::from_secs(3));
        assert_eq!(app.tick_at(now).repaint_after, Some(Duration::from_secs(3)));
    }
}
