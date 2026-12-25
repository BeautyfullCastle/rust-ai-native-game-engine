//! One answer computed on its own thread.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::sync::Arc;

/// A running piece of work. Dropping it asks the thread to stop and does not
/// wait, and a dropped job's answer can never arrive.
pub(crate) struct Job<T> {
    answer: Receiver<T>,
    cancel: Arc<AtomicBool>,
}

impl<T: Send + 'static> Job<T> {
    /// Runs `work` on a new thread, then calls `wake`.
    pub(crate) fn spawn(
        work: impl FnOnce(&AtomicBool) -> T + Send + 'static,
        wake: impl FnOnce() + Send + 'static,
    ) -> std::io::Result<Job<T>> {
        let (send, answer) = channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let cancelled = cancel.clone();
        std::thread::Builder::new()
            .name("orr-files".into())
            .spawn(move || {
                let value = work(&cancelled);
                // The send fails only when the job was dropped, so nobody waits.
                if send.send(value).is_ok() {
                    wake();
                }
            })?;
        Ok(Job { answer, cancel })
    }

    /// `None` while running. An error when the thread ended without an answer.
    pub(crate) fn poll(&self) -> Option<Result<T, &'static str>> {
        match self.answer.try_recv() {
            Ok(value) => Some(Ok(value)),
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => Some(Err("the background thread stopped")),
        }
    }
}

impl<T> Drop for Job<T> {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Relaxed);
    }
}
