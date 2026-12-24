//! What a lease may act on, pinned to one process, window and document.

use lattice_harness_api::computer::LogicalPoint;
use serde::{Deserialize, Serialize};

/// A process named by more than its reusable process number.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    pub started: u64,
    pub signature: String,
}

/// Scheme, host and port of a page.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Origin {
    pub scheme: String,
    pub host: String,
    pub port: u16,
}

impl Origin {
    pub fn new(scheme: &str, host: &str, port: u16) -> Self {
        Self {
            scheme: scheme.to_ascii_lowercase(),
            host: host.trim_end_matches('.').to_ascii_lowercase(),
            port,
        }
    }

    pub fn label(&self) -> String {
        format!("{}://{}:{}", self.scheme, self.host, self.port)
    }
}

/// The exact surface an action is bound to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SurfacePin {
    Native {
        process: ProcessIdentity,
        window: u64,
        element: [u8; 32],
    },
    Browser {
        process: ProcessIdentity,
        profile: String,
        tab_id: String,
        document_id: String,
        frame_id: String,
        top_origin: Origin,
        frame_origin: Origin,
        nav_epoch: u64,
    },
    Ide {
        adapter: String,
        document: String,
        revision: u64,
        workspace_trusted: bool,
    },
}

impl SurfacePin {
    pub fn process(&self) -> Option<&ProcessIdentity> {
        match self {
            Self::Native { process, .. } | Self::Browser { process, .. } => Some(process),
            Self::Ide { .. } => None,
        }
    }

    /// Origins a page action touches, both the visible one and the frame's.
    pub fn origins(&self) -> Vec<&Origin> {
        match self {
            Self::Browser {
                top_origin,
                frame_origin,
                ..
            } => vec![top_origin, frame_origin],
            Self::Native { .. } | Self::Ide { .. } => Vec::new(),
        }
    }
}

/// One surface inside a lease, by the application a person can recognize.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TargetPin {
    pub app: String,
    pub process: ProcessIdentity,
    pub window: Option<u64>,
    pub origins: Vec<Origin>,
    pub documents: Vec<String>,
}

impl TargetPin {
    /// Whether `surface` lies inside this pin.
    pub fn covers(&self, surface: &SurfacePin) -> bool {
        match surface {
            SurfacePin::Native {
                process, window, ..
            } => process == &self.process && self.window.is_none_or(|pinned| pinned == *window),
            SurfacePin::Browser { process, .. } => {
                process == &self.process
                    && surface
                        .origins()
                        .iter()
                        .all(|origin| self.origins.contains(origin))
            }
            SurfacePin::Ide {
                document,
                workspace_trusted,
                ..
            } => *workspace_trusted && self.documents.contains(document),
        }
    }
}

/// The window the system reports as topmost at a point.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowAtPoint {
    pub at: LogicalPoint,
    pub process: ProcessIdentity,
    pub window: u64,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn process(pid: u32, started: u64) -> ProcessIdentity {
        ProcessIdentity {
            pid,
            started,
            signature: "team.app".into(),
        }
    }

    #[test]
    fn a_reused_process_number_is_another_target() {
        let pin = TargetPin {
            app: "Notes".into(),
            process: process(7, 100),
            window: Some(3),
            origins: Vec::new(),
            documents: Vec::new(),
        };
        let surface = |process, window| SurfacePin::Native {
            process,
            window,
            element: [0; 32],
        };
        assert!(pin.covers(&surface(process(7, 100), 3)));
        assert!(!pin.covers(&surface(process(7, 101), 3)));
        assert!(!pin.covers(&surface(process(7, 100), 4)));
    }

    #[test]
    fn an_embedded_frame_of_another_origin_is_outside_the_pin() {
        let bank = Origin::new("https", "Bank.example.", 443);
        let pin = TargetPin {
            app: "Browser".into(),
            process: process(9, 1),
            window: None,
            origins: vec![bank.clone()],
            documents: Vec::new(),
        };
        let page = |frame_origin| SurfacePin::Browser {
            process: process(9, 1),
            profile: "p".into(),
            tab_id: "t".into(),
            document_id: "d".into(),
            frame_id: "f".into(),
            top_origin: Origin::new("HTTPS", "bank.example", 443),
            frame_origin,
            nav_epoch: 1,
        };
        assert!(pin.covers(&page(bank)));
        assert!(!pin.covers(&page(Origin::new("https", "ads.example", 443))));
    }
}
