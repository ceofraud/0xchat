//! Bounded ordered events and one replaceable progress value per transfer.
use super::{DccEvent, Waker};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Queued DCC lifecycle events before a sender has to wait on the GUI.
const EVENT_QUEUE: usize = 4096;

/// Live DCC worker threads admitted at once. Counted on top of the manager's
/// active rows because a cancelled connect can still be inside an OS call.
const MAX_WORKERS: usize = 128;

#[derive(Clone)]
pub(super) struct EventSender {
    tx: mpsc::SyncSender<DccEvent>,
    progress: Arc<Mutex<HashMap<u64, u64>>>,
    waker: Waker,
    stopped: Arc<AtomicBool>,
    workers: Arc<Mutex<Vec<JoinHandle<()>>>>,
}

impl EventSender {
    pub fn new(waker: Waker) -> (Self, mpsc::Receiver<DccEvent>) {
        let (tx, rx) = mpsc::sync_channel(EVENT_QUEUE);
        (
            Self {
                tx,
                progress: Arc::default(),
                waker,
                stopped: Arc::default(),
                workers: Arc::default(),
            },
            rx,
        )
    }

    pub fn send(&self, event: DccEvent) -> Result<(), ()> {
        if let DccEvent::TransferProgress { id, bytes } = event {
            self.progress.lock().unwrap().insert(id, bytes);
            self.waker.wake();
            return Ok(());
        }
        // Only lifecycle events use a waiting send. Wake before waiting as
        // well as after delivery so a full queue always has an awake consumer.
        self.waker.wake();
        let mut event = event;
        loop {
            if self.stopping() {
                return Err(());
            }
            match self.tx.try_send(event) {
                Ok(()) => break,
                Err(mpsc::TrySendError::Disconnected(_)) => return Err(()),
                Err(mpsc::TrySendError::Full(value)) => {
                    event = value;
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        }
        self.waker.wake();
        Ok(())
    }

    pub fn try_chat(&self, id: u64, line: String) -> Result<(), ()> {
        self.tx
            .try_send(DccEvent::ChatLine { id, line })
            .map_err(|_| ())?;
        self.waker.wake();
        Ok(())
    }

    pub fn stopping(&self) -> bool {
        self.stopped.load(Ordering::Relaxed)
    }

    pub fn spawn(&self, work: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
        let mut workers = self.workers.lock().unwrap();
        let mut i = 0;
        while i < workers.len() {
            if workers[i].is_finished() {
                let _ = workers.swap_remove(i).join();
            } else {
                i += 1;
            }
        }
        // Counting live workers as well as the manager's active rows is what
        // stops rapid cancel/retry from bypassing the admission limit.
        if workers.len() >= MAX_WORKERS {
            return Err(std::io::Error::new(
                std::io::ErrorKind::WouldBlock,
                "DCC worker limit reached",
            ));
        }
        let handle = std::thread::Builder::new().name("dcc".into()).spawn(work)?;
        workers.push(handle);
        Ok(())
    }

    pub fn stop(&self) {
        self.stopped.store(true, Ordering::Relaxed);
    }

    pub fn wait(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let mut workers = self.workers.lock().unwrap();
            let mut i = 0;
            while i < workers.len() {
                if workers[i].is_finished() {
                    let _ = workers.swap_remove(i).join();
                } else {
                    i += 1;
                }
            }
            if workers.is_empty() {
                return true;
            }
            drop(workers);
            if Instant::now() >= deadline {
                return false;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    pub fn take_progress(&self) -> HashMap<u64, u64> {
        std::mem::take(&mut *self.progress.lock().unwrap())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn progress_is_coalesced_and_chat_queue_has_a_hard_limit() {
        let (tx, rx) = EventSender::new(Waker::noop());
        for bytes in 0..10_000 {
            tx.send(DccEvent::TransferProgress { id: 1, bytes })
                .unwrap();
        }
        assert_eq!(tx.take_progress(), HashMap::from([(1, 9999)]));
        assert!(rx.try_recv().is_err());
        for _ in 0..4096 {
            tx.try_chat(1, "line".into()).unwrap();
        }
        assert!(tx.try_chat(1, "overflow".into()).is_err());
        assert_eq!(rx.try_iter().count(), 4096);
    }
}
