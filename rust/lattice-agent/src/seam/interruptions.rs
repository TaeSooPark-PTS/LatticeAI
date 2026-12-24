//! Stops the running work of one person at once, for example because they began to speak.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

use tokio::sync::watch;

/// Told to whoever waits for a run that was interrupted.
pub const INTERRUPTED: &str = "The run was stopped because its owner interrupted it.";

/// The interruptions of everybody who runs agents here.
#[derive(Debug, Clone, Default)]
pub struct Interruptions(Arc<Mutex<HashMap<String, watch::Sender<u64>>>>);

/// Belongs to one run. It is over from the first interruption after the run began.
#[derive(Debug, Clone)]
pub struct Ticket {
    began: u64,
    now: watch::Receiver<u64>,
}

impl Interruptions {
    fn with<T>(&self, user: &str, act: impl FnOnce(&watch::Sender<u64>) -> T) -> T {
        let mut people = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        act(people
            .entry(user.trim().to_lowercase())
            .or_insert_with(|| watch::channel(0).0))
    }

    /// Stops what this person started. Runs that begin afterwards are not affected.
    pub fn interrupt(&self, user: &str) {
        self.with(user, |count| {
            count.send_modify(|count| *count = count.wrapping_add(1));
        });
    }

    /// A ticket for a run that begins now.
    pub fn ticket(&self, user: Option<&str>) -> Ticket {
        self.with(user.unwrap_or_default(), |count| Ticket {
            began: *count.borrow(),
            now: count.subscribe(),
        })
    }
}

impl Ticket {
    pub fn is_over(&self) -> bool {
        *self.now.borrow() != self.began
    }

    /// Returns when the run has to stop.
    pub async fn over(&self) {
        let mut now = self.now.clone();
        let began = self.began;
        if now.wait_for(|count| *count != began).await.is_err() {
            std::future::pending::<()>().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn an_interruption_ends_the_runs_of_one_person_that_had_begun() {
        let interruptions = Interruptions::default();
        let (mine, other) = (
            interruptions.ticket(Some("Kim@example.com")),
            interruptions.ticket(None),
        );
        let waits = tokio::spawn({
            let mine = mine.clone();
            async move { mine.over().await }
        });
        interruptions.interrupt("kim@example.com");
        tokio::time::timeout(Duration::from_secs(2), waits)
            .await
            .expect("told")
            .expect("task");
        assert!(mine.is_over() && !other.is_over());
        assert!(!interruptions.ticket(Some("kim@example.com")).is_over());
        assert!(
            tokio::time::timeout(Duration::from_millis(20), other.over())
                .await
                .is_err()
        );
    }
}
