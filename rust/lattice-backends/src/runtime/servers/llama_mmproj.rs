use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const CACHE_FILE: &str = "mmproj_compat.json";
const CACHE_SCHEMA: &str = "lattice.mmproj-compat.v1";
const PROJECTOR_FAILURES: [&str; 3] = [
    "unknown projector type",
    "mtmd_init_from_file",
    "load_hparams",
];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum MultimodalStatus {
    Absent,
    Unverified,
    Ready,
    EngineUpgradeRequired {
        projector_type: Option<String>,
        engine_build: String,
    },
}

impl MultimodalStatus {
    pub fn blocks_mmproj(&self) -> bool {
        matches!(self, Self::EngineUpgradeRequired { .. })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MmprojVerdict {
    Compatible,
    Incompatible,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MmprojRecord {
    pub verdict: MmprojVerdict,
    pub projector_type: Option<String>,
    pub engine_build: String,
    pub mmproj: String,
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct CacheFile {
    schema: String,
    entries: BTreeMap<String, MmprojRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MmprojCompatCache {
    path: PathBuf,
}

pub fn is_projector_failure(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    PROJECTOR_FAILURES
        .iter()
        .any(|marker| lower.contains(marker))
}

fn projector_excerpt(text: &str) -> Option<String> {
    text.lines()
        .rev()
        .find(|line| is_projector_failure(line))
        .map(|line| line.trim().chars().take(512).collect())
}

impl MmprojCompatCache {
    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    pub fn in_runtime_dir(runtime_dir: &Path) -> Self {
        Self::new(runtime_dir.join(CACHE_FILE))
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn key(mmproj: &Path, projector_type: Option<&str>, engine_build: &str) -> String {
        let name = mmproj
            .file_name()
            .map(|name| name.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let bytes = std::fs::metadata(mmproj).map_or(0, |meta| meta.len());
        format!(
            "{name}|{bytes}|{}|{engine_build}",
            projector_type.unwrap_or("")
        )
    }

    fn load(&self) -> CacheFile {
        std::fs::read_to_string(&self.path)
            .ok()
            .and_then(|raw| serde_json::from_str::<CacheFile>(&raw).ok())
            .filter(|file| file.schema == CACHE_SCHEMA)
            .unwrap_or_default()
    }

    pub fn lookup(&self, mmproj: &Path, engine_build: &str) -> Option<MmprojRecord> {
        let projector = lattice_model_manifest::gguf_projector_type(mmproj);
        self.load()
            .entries
            .get(&Self::key(mmproj, projector.as_deref(), engine_build))
            .cloned()
    }

    pub fn status(&self, mmproj: Option<&Path>, engine_build: &str) -> MultimodalStatus {
        let Some(mmproj) = mmproj else {
            return MultimodalStatus::Absent;
        };
        match self.lookup(mmproj, engine_build) {
            Some(record) if record.verdict == MmprojVerdict::Incompatible => {
                MultimodalStatus::EngineUpgradeRequired {
                    projector_type: record.projector_type,
                    engine_build: record.engine_build,
                }
            }
            Some(_) => MultimodalStatus::Ready,
            None => MultimodalStatus::Unverified,
        }
    }

    pub fn record(
        &self,
        mmproj: &Path,
        engine_build: &str,
        verdict: MmprojVerdict,
        engine_output: &str,
    ) -> std::io::Result<MultimodalStatus> {
        let projector_type = lattice_model_manifest::gguf_projector_type(mmproj);
        let key = Self::key(mmproj, projector_type.as_deref(), engine_build);
        let mut file = self.load();
        file.schema = CACHE_SCHEMA.to_string();
        file.entries.insert(
            key,
            MmprojRecord {
                verdict,
                projector_type: projector_type.clone(),
                engine_build: engine_build.to_string(),
                mmproj: mmproj.to_string_lossy().into_owned(),
                detail: match verdict {
                    MmprojVerdict::Incompatible => projector_excerpt(engine_output),
                    MmprojVerdict::Compatible => None,
                },
            },
        );
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let body = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
        let staged = self.path.with_extension("json.tmp");
        std::fs::write(&staged, body)?;
        std::fs::rename(&staged, &self.path)?;
        Ok(match verdict {
            MmprojVerdict::Compatible => MultimodalStatus::Ready,
            MmprojVerdict::Incompatible => MultimodalStatus::EngineUpgradeRequired {
                projector_type,
                engine_build: engine_build.to_string(),
            },
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MUSE_FAILURE: &str = "llama_model_loader: loaded meta data\nmtmd_init_from_file: error: load_hparams: unknown projector type: muse-glimmer-1.5\nmain: exiting due to model loading error";

    #[test]
    fn projector_failures_are_recognised_from_engine_output() {
        assert!(is_projector_failure(MUSE_FAILURE));
        assert!(is_projector_failure("clip: Unknown projector type"));
        assert!(!is_projector_failure("error: out of memory"));
        assert_eq!(
            projector_excerpt(MUSE_FAILURE).as_deref(),
            Some("mtmd_init_from_file: error: load_hparams: unknown projector type: muse-glimmer-1.5")
        );
    }

    #[test]
    fn the_cache_persists_verdicts_per_engine_build() {
        let dir = tempfile::tempdir().expect("dir");
        let mmproj = dir.path().join("mmproj-Muse-Glimmer-1.5-30B-INT4.gguf");
        std::fs::write(&mmproj, b"not a gguf header").expect("write");
        let cache = MmprojCompatCache::in_runtime_dir(&dir.path().join("runtime"));
        assert_eq!(cache.status(None, "b1"), MultimodalStatus::Absent);
        assert_eq!(
            cache.status(Some(&mmproj), "b1"),
            MultimodalStatus::Unverified
        );
        let recorded = cache
            .record(&mmproj, "b1", MmprojVerdict::Incompatible, MUSE_FAILURE)
            .expect("record");
        assert!(recorded.blocks_mmproj());
        let reopened = MmprojCompatCache::new(cache.path().to_path_buf());
        assert_eq!(
            reopened.status(Some(&mmproj), "b1"),
            MultimodalStatus::EngineUpgradeRequired {
                projector_type: None,
                engine_build: "b1".into()
            }
        );
        let record = reopened.lookup(&mmproj, "b1").expect("record");
        assert!(record
            .detail
            .is_some_and(|d| d.contains("unknown projector type")));
        assert_eq!(
            reopened.status(Some(&mmproj), "b2"),
            MultimodalStatus::Unverified
        );
        reopened
            .record(&mmproj, "b2", MmprojVerdict::Compatible, "")
            .expect("record");
        assert_eq!(
            reopened.status(Some(&mmproj), "b2"),
            MultimodalStatus::Ready
        );
        let value = serde_json::to_value(reopened.status(Some(&mmproj), "b1")).expect("json");
        assert_eq!(value["status"], "engine_upgrade_required");
        assert_eq!(value["engine_build"], "b1");
    }

    #[test]
    fn a_corrupt_cache_reads_as_empty() {
        let dir = tempfile::tempdir().expect("dir");
        let cache = MmprojCompatCache::in_runtime_dir(dir.path());
        std::fs::write(cache.path(), b"{not json").expect("write");
        let mmproj = dir.path().join("mmproj-x.gguf");
        std::fs::write(&mmproj, b"x").expect("write");
        assert_eq!(
            cache.status(Some(&mmproj), "b"),
            MultimodalStatus::Unverified
        );
    }
}
