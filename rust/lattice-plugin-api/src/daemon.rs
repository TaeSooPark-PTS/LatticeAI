//! Messages between the application and `lattice-pluginhostd`.
//!
//! The process holds no authority of its own. Each run names one component and its limits, and
//! everything the component asks for comes back here as [`FromDaemon::Ask`].

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::manifest::{Capabilities, Limits};
use crate::types::{Bytes, Outcome, PackError, Request};
use crate::wire::{Answer, HostCall, InvocationId, Notice};

/// Version of these messages. Both programs ship together, so they must agree exactly.
pub const DAEMON_PROTOCOL: u32 = 1;

/// Most components that run at once, whatever the computer.
pub const MAX_INSTANCES: u32 = 16;

/// Most runs that wait for a free place.
pub const MAX_WAITING: usize = 64;

/// Largest component that is compiled.
pub const MAX_COMPONENT_BYTES: u64 = 64 * 1024 * 1024;

/// Bytes of an output file that travel in one message.
pub const CHUNK_BYTES: usize = 4 * 1024 * 1024;

/// How many components may run at once on a computer with this much memory.
pub fn instances_for_memory(bytes: u64) -> u32 {
    match bytes / (1024 * 1024 * 1024) {
        0..=11 => 2,
        12..=23 => 4,
        24..=39 => 8,
        40..=55 => 12,
        _ => MAX_INSTANCES,
    }
}

/// First message to the process.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Start {
    pub protocol: u32,
    /// Folder for compiled components.
    pub cache_dir: PathBuf,
    /// Secret of this installation, 32 bytes. Compiled components are bound to it.
    pub cache_key: Bytes,
    pub max_instances: u32,
    /// Forgets a component that nobody used for this long.
    pub component_idle_ms: u64,
    /// Ends the process when nothing ran for this long.
    pub process_idle_ms: u64,
}

/// A component file and the checksum that its bundle names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub path: PathBuf,
    pub sha256: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ToDaemon {
    Start(Start),
    /// Compiles a component ahead of its first run. Answered like a run, without a result.
    Prepare {
        invocation: InvocationId,
        component: Component,
    },
    Invoke {
        invocation: InvocationId,
        component: Component,
        capabilities: Box<Capabilities>,
        limits: Limits,
        request: Box<Request>,
    },
    Cancel {
        invocation: InvocationId,
    },
    Answer {
        id: u64,
        answer: Answer,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum FromDaemon {
    Ready {
        protocol: u32,
        engine: String,
    },
    /// The run left the queue. Before this message it had no effect of any kind.
    Started {
        invocation: InvocationId,
    },
    Ask {
        id: u64,
        invocation: InvocationId,
        call: HostCall,
    },
    Notice {
        invocation: InvocationId,
        notice: Notice,
    },
    /// Part of an output file, in order, ahead of `done`.
    Chunk {
        invocation: InvocationId,
        file: usize,
        bytes: Bytes,
    },
    /// Files in the outcome are empty here; their bytes came as chunks.
    Done {
        invocation: InvocationId,
        result: Finished,
    },
    /// The process ends because nothing runs. Runs that did not start go to a new process.
    Closing,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Finished {
    Prepared,
    Outcome(Box<Outcome>),
    Failed(PackError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_computers_run_fewer_components() {
        const GIB: u64 = 1024 * 1024 * 1024;
        let counts = [4, 8, 16, 24, 32, 48, 64, 128].map(|size| instances_for_memory(size * GIB));
        assert_eq!(counts, [2, 2, 4, 8, 8, 12, 16, 16]);
        assert_eq!(instances_for_memory(16 * GIB - GIB / 2), 4);
    }
}
