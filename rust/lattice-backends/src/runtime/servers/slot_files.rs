//! The slots of a llama.cpp server, and how it writes them to files and reads them back.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use serde_json::{json, Value};

use crate::runtime::llama_server::{CompiledArgs, LlamaServerPlan};
use lattice_base::resource::kv::{EngineIdentity, ServerSlots, SlotKeeper, SlotPort, Transfer};

const TRANSFER_TIMEOUT: Duration = Duration::from_secs(60);

/// How long a server that is about to stop may take to write its slots out.
pub(super) const FAREWELL: Duration = Duration::from_secs(20);

pub(super) struct SlotFiles {
    pub client: lattice_egress::Client,
    pub origin: String,
    pub key: String,
}

impl SlotFiles {
    async fn ask(&self, slot: u32, action: &str, file: &str) -> Option<Value> {
        let url = format!("{}/slots/{slot}?action={action}", self.origin);
        let sent = self
            .client
            .post(url)
            .bearer_auth(&self.key)
            .timeout(TRANSFER_TIMEOUT)
            .json(&json!({ "filename": file }))
            .send()
            .await;
        match sent {
            Ok(response) if response.status().is_success() => response.json().await.ok(),
            Ok(response) => {
                tracing::info!(status = %response.status(), "the model server refused to {action} a slot");
                None
            }
            Err(error) => {
                tracing::warn!("the model server did not {action} a slot: {error}");
                None
            }
        }
    }
}

impl SlotPort for SlotFiles {
    fn save<'a>(&'a self, slot: u32, file: &'a str) -> Transfer<'a, Option<u64>> {
        Box::pin(async move { self.ask(slot, "save", file).await?["n_saved"].as_u64() })
    }

    fn restore<'a>(&'a self, slot: u32, file: &'a str) -> Transfer<'a, bool> {
        Box::pin(async move {
            let answer = self.ask(slot, "restore", file).await;
            answer.is_some_and(|answer| answer["n_restored"].as_u64().is_some_and(|n| n > 0))
        })
    }
}

/// Changes when the file does, without reading all of it.
fn file_facts(path: &Path) -> String {
    let facts = std::fs::metadata(path).ok().and_then(|meta| {
        let changed = meta.modified().ok()?;
        let changed = changed.duration_since(std::time::UNIX_EPOCH).ok()?;
        Some((meta.len(), changed.as_nanos()))
    });
    format!("{}:{facts:?}", path.display())
}

/// Everything that decides how the server reads a prompt and how it stores what it read.
fn identity(plan: &LlamaServerPlan, build: &str) -> EngineIdentity {
    let model = format!("{}|{}", plan.alias, file_facts(&plan.model_file));
    let additions: Vec<_> = [&plan.mmproj, &plan.lora]
        .into_iter()
        .map(|file| file.as_deref().map(file_facts))
        .collect();
    let format = format!(
        "{:?}/{:?}/{:?}/{}/{:?}/{:?}/{build}",
        plan.cache_type_k,
        plan.cache_type_v,
        plan.flash_attention,
        plan.ctx_tokens,
        plan.parallel,
        plan.speculative,
    );
    EngineIdentity::new(&model, &format!("{additions:?}"), "gguf", &format)
}

/// The slots to hand out, unless the number that the server runs with is its own choice.
pub(super) fn server_slots(
    plan: &LlamaServerPlan,
    compiled: &CompiledArgs,
    build: &str,
    keeping: Option<(Arc<dyn SlotKeeper>, SlotFiles)>,
) -> Option<ServerSlots> {
    let left_out = |option| {
        compiled
            .dropped
            .iter()
            .any(|dropped| dropped.option == option)
    };
    if left_out("parallel") {
        return None;
    }
    let count = usize::try_from(plan.parallel?).ok()?;
    let engine = identity(plan, build);
    Some(match keeping {
        Some((keeper, files)) if plan.slot_folder.is_some() && !left_out("slot_folder") => {
            ServerSlots::with_keeping(engine, count, keeper, Arc::new(files))
        }
        _ => ServerSlots::new(engine, count),
    })
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    #[test]
    fn another_model_file_build_or_setting_is_another_engine() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("m.gguf");
        std::fs::write(&file, b"one").unwrap();
        let mut plan =
            LlamaServerPlan::from_environment(file.clone(), "m", None, 16.0, 1, &|_: &str| None);
        let first = identity(&plan, "b1");
        plan.port = 2;
        plan.slot_folder = Some(PathBuf::from("/dev/shm/x"));
        assert_eq!(identity(&plan, "b1"), first);
        assert_ne!(identity(&plan, "b2"), first);
        plan.ctx_tokens += 1;
        assert_ne!(identity(&plan, "b1"), first);
        plan.ctx_tokens -= 1;
        std::fs::write(&file, b"another").unwrap();
        assert_ne!(identity(&plan, "b1"), first);
    }
}
