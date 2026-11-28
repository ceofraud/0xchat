//! One writer, at most one pending snapshot per file, and revision-tagged
//! acknowledgements. Serialization and fsync never run on the caller.
use std::io;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use crate::wake::Waker;

/// How long dropping a [`Writer`] waits for the worker to land whatever's
/// already queued — the backstop for drop paths that skip
/// `IrcApp::flush_persistence`, bounded so a wedged filesystem can't hang exit.
const DROP_FLUSH_TIMEOUT: Duration = Duration::from_secs(5);

/// How many files the writer keeps a slot for — one per [`Kind`].
pub(crate) const KINDS: usize = 4;

/// Completed downloads are scheduled before settings, both before the
/// larger channel-history write, and the XDCC catalogue — the largest, and
/// rebuilt from live announcements anyway — last.
const PRIORITY: [usize; KINDS] = [
    Kind::Downloads as usize,
    Kind::Settings as usize,
    Kind::Channels as usize,
    Kind::Packs as usize,
];

/// A kind passed over this many times runs next regardless of priority.
/// Each slot holds at most one coalesced snapshot, so strict priority
/// meant a download record landing between two history writes could hold
/// history off indefinitely — and history is the write that grows, so
/// it's the one that must not be deferred forever.
const STARVATION_LIMIT: u32 = 8;

/// The next slot to write: priority order, unless something has waited too
/// long. Ties among equally starved slots fall back to priority.
fn choose(pending: [bool; KINDS], passed: [u32; KINDS]) -> Option<usize> {
    PRIORITY
        .into_iter()
        .rev()
        .filter(|&i| pending[i])
        .max_by_key(|&i| passed[i])
        .filter(|&i| passed[i] >= STARVATION_LIMIT)
        .or_else(|| PRIORITY.into_iter().find(|&i| pending[i]))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Settings,
    Channels,
    Downloads,
    Packs,
}

type WriteJob = Box<dyn FnOnce() -> io::Result<()> + Send>;
struct Job {
    kind: Kind,
    revision: u64,
    /// The waker submitted *with this job*, not whichever started the
    /// worker: a `Writer` outlives any single caller, so capturing the
    /// first waker would leave later submitters waiting on the wrong one.
    waker: Waker,
    write: WriteJob,
}
pub(crate) struct Completion {
    pub kind: Kind,
    pub revision: u64,
    pub result: io::Result<()>,
}
#[derive(Default)]
struct Queue {
    pending: [Option<Job>; KINDS],
    /// How many times each pending slot has been passed over; see [`choose`].
    passed: [u32; KINDS],
    active: bool,
    stop: bool,
}

#[derive(Default)]
pub(crate) struct Writer {
    shared: Arc<(Mutex<Queue>, Condvar)>,
    worker: Option<JoinHandle<()>>,
    results: Arc<Mutex<[Option<Completion>; KINDS]>>,
}

impl Writer {
    pub fn submit(
        &mut self,
        kind: Kind,
        revision: u64,
        waker: Waker,
        write: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) -> io::Result<()> {
        if self.worker.is_none() {
            let shared = self.shared.clone();
            let results = self.results.clone();
            self.worker = Some(
                std::thread::Builder::new()
                    .name("persistence".into())
                    .spawn(move || {
                        let (lock, ready) = &*shared;
                        loop {
                            let job = {
                                let mut q = lock.lock().unwrap();
                                while q.pending.iter().all(Option::is_none) && !q.stop {
                                    q = ready.wait(q).unwrap();
                                }
                                let pending = std::array::from_fn(|i| q.pending[i].is_some());
                                match choose(pending, q.passed) {
                                    Some(i) => {
                                        q.passed[i] = 0;
                                        let job = q.pending[i].take().expect("chosen slot");
                                        for j in 0..q.pending.len() {
                                            if q.pending[j].is_some() {
                                                q.passed[j] += 1;
                                            }
                                        }
                                        q.active = true;
                                        job
                                    }
                                    None => return,
                                }
                            };
                            let Job {
                                kind,
                                revision,
                                waker,
                                write,
                            } = job;
                            let result =
                                std::panic::catch_unwind(std::panic::AssertUnwindSafe(write))
                                    .unwrap_or_else(|_| {
                                        Err(io::Error::other("persistence worker panicked"))
                                    });
                            results.lock().unwrap()[kind as usize] = Some(Completion {
                                kind,
                                revision,
                                result,
                            });
                            {
                                let mut q = lock.lock().unwrap();
                                q.active = false;
                                ready.notify_all();
                            }
                            waker.wake();
                        }
                    })?,
            );
        }
        let (lock, ready) = &*self.shared;
        lock.lock().unwrap().pending[kind as usize] = Some(Job {
            kind,
            revision,
            waker,
            write: Box::new(write),
        });
        // notify_all, not notify_one: a flush waiter is parked on this same
        // condvar, and waking it instead of the worker would leave the job
        // sitting until that flush timed out
        ready.notify_all();
        Ok(())
    }

    pub fn drain(&self) -> Vec<Completion> {
        self.results
            .lock()
            .unwrap()
            .iter_mut()
            .filter_map(Option::take)
            .collect()
    }

    /// Used only on shutdown or explicit test barriers, never during a frame.
    pub fn flush(&self, timeout: Duration) -> bool {
        let (lock, ready) = &*self.shared;
        let deadline = Instant::now() + timeout;
        let mut q = lock.lock().unwrap();
        while q.active || q.pending.iter().any(Option::is_some) {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return false;
            }
            q = ready.wait_timeout(q, remaining).unwrap().0;
        }
        true
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let Some(worker) = self.worker.take() else {
            return;
        };
        {
            let (lock, ready) = &*self.shared;
            lock.lock().unwrap().stop = true;
            ready.notify_all();
        }
        // stop means "finish what's queued, then exit" — the join is what
        // actually gets the last snapshot onto disk; joining only when
        // is_finished never held this soon after setting the flag, leaving
        // the thread detached and its write abandoned
        if self.flush(DROP_FLUSH_TIMEOUT) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;

    fn wait_for(counter: &AtomicUsize, want: usize) -> bool {
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if counter.load(Ordering::SeqCst) >= want {
                return true;
            }
            std::thread::yield_now();
        }
        false
    }

    #[test]
    fn each_job_wakes_the_waker_it_was_submitted_with() {
        let mut writer = Writer::default();
        let first = Arc::new(AtomicUsize::new(0));
        let second = Arc::new(AtomicUsize::new(0));
        let (a, b) = (first.clone(), second.clone());
        writer
            .submit(
                Kind::Settings,
                1,
                Waker::new(move || {
                    a.fetch_add(1, Ordering::SeqCst);
                }),
                || Ok(()),
            )
            .unwrap();
        assert!(wait_for(&first, 1));
        writer
            .submit(
                Kind::Channels,
                2,
                Waker::new(move || {
                    b.fetch_add(1, Ordering::SeqCst);
                }),
                || Ok(()),
            )
            .unwrap();
        assert!(wait_for(&second, 1));
        assert_eq!(first.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn slow_write_coalesces_pending_snapshots_without_blocking_submit() {
        let mut writer = Writer::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        writer
            .submit(Kind::Channels, 1, Waker::noop(), move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
                Ok(())
            })
            .unwrap();
        started_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        for rev in 2..100 {
            writer
                .submit(Kind::Channels, rev, Waker::noop(), || Ok(()))
                .unwrap();
        }
        assert!(!writer.flush(Duration::ZERO));
        release_tx.send(()).unwrap();
        assert!(writer.flush(Duration::from_secs(2)));
        let revisions: Vec<_> = writer.drain().iter().map(|c| c.revision).collect();
        assert_eq!(revisions, [99]);
    }

    const SETTINGS: usize = Kind::Settings as usize;
    const CHANNELS: usize = Kind::Channels as usize;
    const DOWNLOADS: usize = Kind::Downloads as usize;

    #[test]
    fn priority_yields_once_a_kind_has_been_passed_over_enough() {
        let mut pending = [false; KINDS];
        pending[CHANNELS] = true;
        pending[DOWNLOADS] = true;
        assert_eq!(choose(pending, [0; KINDS]), Some(DOWNLOADS));
        let mut passed = [0; KINDS];
        passed[CHANNELS] = STARVATION_LIMIT - 1;
        assert_eq!(choose(pending, passed), Some(DOWNLOADS));
        passed[CHANNELS] = STARVATION_LIMIT;
        assert_eq!(choose(pending, passed), Some(CHANNELS));
        // equally starved slots still fall back to priority order
        passed[SETTINGS] = STARVATION_LIMIT;
        pending[SETTINGS] = true;
        assert_eq!(choose(pending, passed), Some(SETTINGS));
        assert_eq!(choose([false; KINDS], passed), None);
    }

    #[test]
    fn a_steady_stream_of_downloads_cannot_starve_history() {
        let mut pending = [false; KINDS];
        let mut passed = [0u32; KINDS];
        pending[CHANNELS] = true;
        for _ in 0..=STARVATION_LIMIT {
            pending[DOWNLOADS] = true; // a fresh download record arrives before every pick
            let chosen = choose(pending, passed).expect("something is pending");
            passed[chosen] = 0;
            pending[chosen] = false;
            for j in 0..KINDS {
                if pending[j] {
                    passed[j] += 1;
                }
            }
            if chosen == CHANNELS {
                return;
            }
        }
        panic!("history was never scheduled");
    }

    #[test]
    fn dropping_the_writer_lands_queued_snapshots() {
        let done = Arc::new(AtomicUsize::new(0));
        {
            let mut writer = Writer::default();
            let (release_tx, release_rx) = mpsc::channel::<()>();
            let busy = done.clone();
            writer
                .submit(Kind::Channels, 1, Waker::noop(), move || {
                    release_rx.recv().unwrap();
                    busy.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap();
            let queued = done.clone();
            writer
                .submit(Kind::Settings, 2, Waker::noop(), move || {
                    queued.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                })
                .unwrap();
            // released well after the drop begins, so a drop that didn't
            // wait would reach the assertion with work still outstanding
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                let _ = release_tx.send(());
            });
        }
        assert_eq!(done.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn failed_job_does_not_kill_the_writer() {
        let mut writer = Writer::default();
        writer
            .submit(Kind::Settings, 1, Waker::noop(), || {
                Err(io::Error::other("disk full"))
            })
            .unwrap();
        assert!(writer.flush(Duration::from_secs(2)));
        assert!(writer.drain()[0].result.is_err());
        writer
            .submit(Kind::Settings, 2, Waker::noop(), || Ok(()))
            .unwrap();
        assert!(writer.flush(Duration::from_secs(2)));
        assert!(writer.drain()[0].result.is_ok());
    }
}
