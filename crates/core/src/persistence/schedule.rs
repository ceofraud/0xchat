//! When to snapshot: `IrcApp`'s side of persistence — queueing settings,
//! channel-history, download and XDCC-catalogue snapshots for the
//! [`super::Writer`], and
//! handling its acknowledgements. Called from frame maintenance.

use super::{Completion, Kind, Writer, KINDS};
use crate::app::frame::{HISTORY_SAVE_DEBOUNCE, SAVE_RETRY_DELAY};
use crate::app::IrcApp;
use std::time::{Duration, Instant};

#[derive(Default)]
pub(crate) struct Persistence {
    writer: Writer,
    queued: [Option<u64>; KINDS],
    settings_revision: u64,
    announce_settings: bool,
}

impl IrcApp {
    pub(crate) fn snapshot_channel_history(&mut self, now: Instant) {
        if !self.ui.save_channel_history {
            self.history_save_due = None;
            return;
        }
        let mut changed = false;
        let limit = self.ui.channel_history_lines;
        // runs every frame, so the common case (nothing moved) must not
        // allocate: staleness is an integer compare against
        // Channel::history_revision; server key and folded name are built
        // only once a session is known to have something to capture
        for si in 0..self.sessions.len() {
            let session = &self.sessions[si];
            let stale = |c: &crate::model::Channel| c.history_revision != c.transcript.total_ever();
            if !session.channels.iter().any(stale) {
                continue;
            }
            // cloned once per session with something to capture, not per channel per frame
            let server = session.server_key().to_string();
            for ci in 0..self.sessions[si].channels.len() {
                let channel = &self.sessions[si].channels[ci];
                let revision = channel.transcript.total_ever();
                if channel.history_revision == revision {
                    continue;
                }
                self.channel_history
                    .capture_channel(&server, channel, limit);
                self.sessions[si].channels[ci].history_revision = revision;
                changed = true;
            }
        }
        if changed && self.channel_history.is_dirty() && self.history_save_due.is_none() {
            self.history_save_due = Some(now + HISTORY_SAVE_DEBOUNCE);
        }
    }

    pub(crate) fn history_queued(&self) -> bool {
        self.persistence.queued[Kind::Channels as usize] == Some(self.channel_history.revision())
    }

    pub(crate) fn queue_history(&mut self) {
        if !self.ui.save_channel_history
            || !self.channel_history.is_dirty()
            || self.history_queued()
        {
            return;
        }
        let rev = self.channel_history.revision();
        let mut snapshot = self.channel_history.clone();
        self.submit_save(Kind::Channels, rev, move || snapshot.save_if_dirty(true));
    }

    pub(crate) fn queue_downloads(&mut self) {
        let rev = self.dcc.download_history.revision();
        if !self.dcc.track_downloads
            || !self.dcc.download_history.is_dirty()
            || self.persistence.queued[Kind::Downloads as usize] == Some(rev)
        {
            return;
        }
        let mut snapshot = self.dcc.download_history.clone();
        self.submit_save(Kind::Downloads, rev, move || snapshot.save_if_dirty(true));
    }

    pub(crate) fn xdcc_queued(&self) -> bool {
        self.persistence.queued[Kind::Packs as usize] == Some(self.xdcc.revision)
    }

    pub(crate) fn queue_xdcc_packs(&mut self) {
        if !self.ui.save_xdcc_packs || !self.xdcc.is_dirty() || self.xdcc_queued() {
            return;
        }
        let rev = self.xdcc.revision;
        let snapshot = self.xdcc.snapshot();
        self.submit_save(Kind::Packs, rev, move || snapshot.save());
    }

    fn submit_save(
        &mut self,
        kind: Kind,
        revision: u64,
        write: impl FnOnce() -> std::io::Result<()> + Send + 'static,
    ) {
        self.persistence.queued[kind as usize] = Some(revision);
        if let Err(error) =
            self.persistence
                .writer
                .submit(kind, revision, self.waker.clone(), write)
        {
            self.complete_save(
                Completion {
                    kind,
                    revision,
                    result: Err(error),
                },
                Instant::now(),
            );
        }
    }

    /// Queue current settings; success is reported only after the write completes.
    pub fn save_settings(&mut self) {
        self.persistence.announce_settings = true;
        self.status = "Saving settings…".into();
        self.save_settings_quiet();
    }

    /// Queue settings without a success notification. Failures remain visible.
    pub fn save_settings_quiet(&mut self) {
        self.persistence.settings_revision += 1;
        let revision = self.persistence.settings_revision;
        let config = self.current_config();
        self.submit_save(Kind::Settings, revision, move || config.save());
    }

    /// Capture and queue the latest channel history, including closing channels.
    pub fn flush_channel_history(&mut self) {
        self.snapshot_channel_history(Instant::now());
        self.queue_history();
        self.history_save_due = None;
    }

    pub fn flush_download_history(&mut self) {
        self.queue_downloads();
    }

    /// Queue the XDCC catalogue now rather than at its debounce — on exit.
    pub fn flush_xdcc_packs(&mut self) {
        self.queue_xdcc_packs();
        self.xdcc_save_due = None;
    }

    /// Shutdown barrier. Returns false on timeout or an unsaved failed write.
    pub fn flush_persistence(&mut self, timeout: Duration) -> bool {
        let finished = self.persistence.writer.flush(timeout);
        self.poll_persistence(Instant::now());
        finished
            && self.settings_save_error.is_none()
            && self.history_save_error.is_none()
            && self.download_history_save_error.is_none()
            && self.xdcc_save_error.is_none()
    }

    pub(crate) fn poll_persistence(&mut self, now: Instant) {
        for completion in self.persistence.writer.drain() {
            self.complete_save(completion, now);
        }
    }

    fn complete_save(&mut self, completion: Completion, now: Instant) {
        let Completion {
            kind,
            revision,
            result,
        } = completion;
        let latest = self.persistence.queued[kind as usize] == Some(revision);
        if latest {
            self.persistence.queued[kind as usize] = None;
        }
        // a newer queued snapshot supersedes this acknowledgement and error
        if !latest {
            return;
        }
        let (error, label) = match kind {
            Kind::Settings => (&mut self.settings_save_error, "config"),
            Kind::Channels => (&mut self.history_save_error, "history"),
            Kind::Downloads => (&mut self.download_history_save_error, "downloads"),
            Kind::Packs => (&mut self.xdcc_save_error, "XDCC packs"),
        };
        match result {
            Ok(()) => {
                let recovered = error.take().is_some();
                match kind {
                    Kind::Settings => {
                        // a newer edit may have armed a debounce without
                        // submitting its snapshot yet; this ack must not
                        // cancel that pending save
                        if std::mem::take(&mut self.persistence.announce_settings) {
                            self.status = "Settings saved".into();
                            self.notify(crate::model::NoticeKind::Info, "Settings saved");
                            self.push_server_line("[config] settings saved".into());
                        }
                    }
                    Kind::Channels => self.channel_history.acknowledge(revision),
                    Kind::Downloads => self.dcc.download_history.acknowledge(revision),
                    Kind::Packs => self.xdcc.acknowledge(revision),
                }
                if recovered {
                    self.push_server_line(format!("[{label}] saved again"));
                }
            }
            Err(e) => {
                let message = e.to_string();
                let changed = error.as_deref() != Some(&message);
                *error = Some(message.clone());
                match kind {
                    Kind::Settings => self.settings_save_due = Some(now + SAVE_RETRY_DELAY),
                    Kind::Channels => self.history_save_due = Some(now + SAVE_RETRY_DELAY),
                    Kind::Downloads => {
                        self.download_history_save_due = Some(now + SAVE_RETRY_DELAY)
                    }
                    Kind::Packs => self.xdcc_save_due = Some(now + SAVE_RETRY_DELAY),
                }
                if changed {
                    self.status = format!("Save failed: {message}");
                    self.notify(
                        crate::model::NoticeKind::Error,
                        format!("Couldn't save {label}: {message}"),
                    );
                    self.push_server_line(format!("[{label}] save failed: {message}"));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn older_success_does_not_cancel_a_newer_settings_debounce() {
        let mut app = IrcApp::for_test();
        let now = Instant::now();
        let due = now + Duration::from_millis(700);
        app.persistence.queued[Kind::Settings as usize] = Some(1);
        app.settings_save_due = Some(due);
        app.complete_save(
            Completion {
                kind: Kind::Settings,
                revision: 1,
                result: Ok(()),
            },
            now,
        );
        assert_eq!(app.settings_save_due, Some(due));
    }

    #[test]
    fn failed_download_save_retries_on_an_idle_deadline() {
        let mut app = IrcApp::for_test();
        app.dcc.track_downloads = true;
        app.dcc
            .download_history
            .record("a".into(), 1, "peer".into(), "a".into());
        let revision = app.dcc.download_history.revision();
        app.persistence.queued[Kind::Downloads as usize] = Some(revision);
        let now = Instant::now();
        app.complete_save(
            Completion {
                kind: Kind::Downloads,
                revision,
                result: Err(std::io::Error::other("disk full")),
            },
            now,
        );
        assert_eq!(app.tick_at(now).repaint_after, Some(SAVE_RETRY_DELAY));
        assert!(app.dcc.download_history.is_dirty());
    }
}
