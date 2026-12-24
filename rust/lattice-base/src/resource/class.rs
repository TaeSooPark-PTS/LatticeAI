use std::future::Future;

use lattice_sys::ThreadQos;
use serde::Serialize;

/// How urgent a piece of work is. Every registered task names its class.
///
/// The order is the order in which waiting work gets processor time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum WorkClass {
    /// Stopping, revoking and releasing held input. Never waits for a queue.
    Safety,
    /// Reactions within one frame, such as voice activity and hit tests.
    Realtime,
    /// Someone is waiting for the answer: chat, voice, interactive search.
    Interactive,
    /// Visible work that takes longer: image models, text recognition, 3D.
    Foreground,
    /// Ingest and media work that nobody watches.
    Background,
    /// Upkeep that waits until the computer is idle and on mains power.
    Maintenance,
    /// Work that may turn out to be unneeded. Stops on battery.
    Speculative,
}

tokio::task_local! {
    static CURRENT: WorkClass;
}

impl WorkClass {
    pub const COUNT: usize = 7;

    pub fn rank(self) -> usize {
        self as usize
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Safety => "safety",
            Self::Realtime => "realtime",
            Self::Interactive => "interactive",
            Self::Foreground => "foreground",
            Self::Background => "background",
            Self::Maintenance => "maintenance",
            Self::Speculative => "speculative",
        }
    }

    /// Whether somebody waits for this work, so that upkeep must stay away.
    pub fn is_demand(self) -> bool {
        self <= Self::Foreground
    }

    pub fn thread_qos(self) -> ThreadQos {
        match self {
            Self::Safety | Self::Realtime => ThreadQos::UserInteractive,
            Self::Interactive | Self::Foreground => ThreadQos::UserInitiated,
            Self::Background => ThreadQos::Utility,
            Self::Maintenance | Self::Speculative => ThreadQos::Background,
        }
    }

    /// The class of the registered task that is running, or `otherwise` outside of one.
    ///
    /// Shared code such as the embedder uses this, so that the same call is interactive for a
    /// search and background for an ingest.
    pub fn current_or(otherwise: Self) -> Self {
        CURRENT.try_with(|class| *class).unwrap_or(otherwise)
    }

    /// Runs `future` as work of this class.
    pub async fn scope<F: Future>(self, future: F) -> F::Output {
        CURRENT.scope(self, future).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn nested_work_takes_the_class_of_the_task_around_it() {
        assert_eq!(
            WorkClass::current_or(WorkClass::Interactive),
            WorkClass::Interactive
        );
        let inner = WorkClass::Background
            .scope(async { WorkClass::current_or(WorkClass::Interactive) })
            .await;
        assert_eq!(inner, WorkClass::Background);
        assert!(WorkClass::Foreground.is_demand());
        assert!(!WorkClass::Background.is_demand());
        assert_eq!(WorkClass::Speculative.rank() + 1, WorkClass::COUNT);
    }
}
