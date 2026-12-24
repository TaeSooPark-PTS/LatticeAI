use serde::{Deserialize, Serialize};

/// Where a model executes, which decides whether a prompt leaves the machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionLocation {
    LocalOnly,
    LanMesh,
    CloudEgress,
}

impl ExecutionLocation {
    pub fn is_local(self) -> bool {
        self == Self::LocalOnly
    }
}

/// A model backend as the host built it.
///
/// The location comes from how the backend runs: inside this process, or at
/// the address its requests go to. Nothing reads it from the name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackendDescriptor {
    pub model: String,
    pub location: ExecutionLocation,
}

impl BackendDescriptor {
    pub fn new(model: impl Into<String>, location: ExecutionLocation) -> Self {
        Self {
            model: model.into(),
            location,
        }
    }

    /// A model that runs on files of this machine, inside this process.
    pub fn in_process(model: impl Into<String>) -> Self {
        Self::new(model, ExecutionLocation::LocalOnly)
    }
}

/// Every declared backend, by the part of the host that built it.
///
/// Two parts may declare one name. The furthest location then counts, so a
/// local declaration never hides a remote one.
#[derive(Debug, Clone, Default)]
pub struct BackendDirectory {
    sources: std::collections::BTreeMap<&'static str, Vec<BackendDescriptor>>,
}

impl BackendDirectory {
    /// Replaces everything `source` declared before.
    pub fn declare(&mut self, source: &'static str, backends: Vec<BackendDescriptor>) {
        self.sources.insert(source, backends);
    }

    /// The location of a declared model, and nothing for an unknown name.
    pub fn locate(&self, model: &str) -> Option<ExecutionLocation> {
        self.sources
            .values()
            .flatten()
            .filter(|backend| backend.model == model)
            .map(|backend| backend.location)
            .max()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_furthest_declaration_counts_and_a_new_one_replaces_the_old() {
        let mut directory = BackendDirectory::default();
        assert_eq!(directory.locate("m"), None);
        directory.declare("media", vec![BackendDescriptor::in_process("m")]);
        assert_eq!(directory.locate("m"), Some(ExecutionLocation::LocalOnly));
        directory.declare(
            "lanes",
            vec![BackendDescriptor::new("m", ExecutionLocation::CloudEgress)],
        );
        assert_eq!(directory.locate("m"), Some(ExecutionLocation::CloudEgress));
        directory.declare("lanes", Vec::new());
        assert_eq!(directory.locate("m"), Some(ExecutionLocation::LocalOnly));
    }
}
