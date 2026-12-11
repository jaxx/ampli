//! Work that runs off the UI thread and reports back by message.

use std::thread;

use crossbeam_channel::{Receiver, Sender, unbounded};

/// Identifies a job started by [`Jobs::spawn`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct JobId(u64);

/// Runs closures on background threads; the UI thread collects the results with
/// [`Jobs::poll`] (e.g. once per frame), so it never waits on the network.
#[derive(Debug)]
pub struct Jobs<T> {
    tx: Sender<(JobId, T)>,
    rx: Receiver<(JobId, T)>,
    next: u64,
}

impl<T: Send + 'static> Default for Jobs<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T: Send + 'static> Jobs<T> {
    pub fn new() -> Self {
        let (tx, rx) = unbounded();
        Jobs { tx, rx, next: 0 }
    }

    /// Starts `work` on its own thread. A job whose result is no longer wanted simply has
    /// its result ignored by the caller (compare the [`JobId`]).
    pub fn spawn(&mut self, work: impl FnOnce() -> T + Send + 'static) -> JobId {
        let id = JobId(self.next);
        self.next += 1;
        let tx = self.tx.clone();
        let spawned = thread::Builder::new()
            .name("ampli-net job".into())
            .spawn(move || {
                let _ = tx.send((id, work()));
            });
        if let Err(e) = spawned {
            eprintln!("cannot start a background job: {e}");
        }
        id
    }

    /// Results of finished jobs, without waiting.
    pub fn poll(&self) -> Vec<(JobId, T)> {
        self.rx.try_iter().collect()
    }

    /// Waits for the next result (tests and command-line use).
    pub fn wait(&self) -> Option<(JobId, T)> {
        self.rx.recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn results_come_back_with_their_ids() {
        let mut jobs = Jobs::new();
        let a = jobs.spawn(|| 1);
        let b = jobs.spawn(|| 2);
        assert_ne!(a, b);
        let mut results = vec![jobs.wait().unwrap(), jobs.wait().unwrap()];
        results.sort();
        assert_eq!(results, vec![(a, 1), (b, 2)]);
        assert!(jobs.poll().is_empty());
    }
}
