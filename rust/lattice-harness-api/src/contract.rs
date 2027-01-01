//! Which versions of what Lattice AI stores and says to other processes this build works with.
//!
//! A new major version may change anything. A new minor version may only add, so either side of
//! one major version works with the other.

use std::fmt;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct Version {
    pub major: u32,
    #[serde(default)]
    pub minor: u32,
}

impl Version {
    pub const fn new(major: u32, minor: u32) -> Self {
        Self { major, minor }
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

/// The versions of one format, from the oldest this build still accepts to the one it writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Contract {
    pub name: &'static str,
    pub oldest: Version,
    pub current: Version,
}

/// What passes between the processes of one installation.
pub const IPC: Contract = Contract {
    name: "process protocol",
    oldest: Version::new(1, 0),
    current: Version::new(1, 0),
};

/// The `.latticebrain` file.
pub const ARCHIVE: Contract = Contract {
    name: ".latticebrain format",
    oldest: Version::new(1, 0),
    current: Version::new(1, 0),
};

/// The v16.3 adapter ("Add-ons") runtime and event contract.
pub const ADAPTER: Contract = Contract {
    name: "adapter contract",
    oldest: Version::new(1, 0),
    current: Version::new(1, 0),
};

/// The v16.3 Local Swarm planning, run, and event contract.
pub const SWARM: Contract = Contract {
    name: "local swarm contract",
    oldest: Version::new(1, 0),
    current: Version::new(1, 0),
};

/// Why a version is not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mismatch {
    TooNew { contract: Contract, found: Version },
    TooOld { contract: Contract, found: Version },
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooNew { contract, found } => write!(
                f,
                "{} {found} is newer than this build understands ({}); update Lattice AI",
                contract.name, contract.current
            ),
            Self::TooOld { contract, found } => write!(
                f,
                "{} {found} is older than this build accepts ({})",
                contract.name, contract.oldest
            ),
        }
    }
}

impl std::error::Error for Mismatch {}

impl Contract {
    /// The version both sides know, for something of version `found`.
    pub fn agree(&self, found: Version) -> Result<Version, Mismatch> {
        if found.major > self.current.major {
            return Err(Mismatch::TooNew {
                contract: *self,
                found,
            });
        }
        if found < self.oldest {
            return Err(Mismatch::TooOld {
                contract: *self,
                found,
            });
        }
        Ok(found.min(self.current))
    }
}
