//! Files of adapters, as PEFT names and reads them.

use std::collections::{BTreeMap, BTreeSet};

use lattice_pack_sdk::{PackError, PackResult};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::adapter::{Adapter, Method};
use crate::files::{write, Tensors};
use crate::model::{Model, PARTS};

const BEFORE: &str = "base_model.model.";

/// The part of `adapter_config.json` that this program writes and reads.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Worn {
    pub peft_type: String,
    pub task_type: String,
    pub r: usize,
    pub lora_alpha: f32,
    #[serde(default)]
    pub use_dora: bool,
    #[serde(default)]
    pub use_rslora: bool,
    pub target_modules: BTreeSet<String>,
}

impl Model {
    /// The adapters on this model as a file, and what goes beside it.
    pub fn worn(&self) -> Option<(Vec<u8>, Worn)> {
        let mut tensors = BTreeMap::new();
        let mut about: Option<Worn> = None;
        for (at, layer) in self.layers.iter().enumerate() {
            for (part, called) in layer.parts.iter().zip(PARTS) {
                let Some(adapter) = &part.adapter else {
                    continue;
                };
                let name = |kind: &str| format!("{BEFORE}model.layers.{at}.{called}.{kind}");
                let rank = adapter.rank;
                let down = (vec![rank, part.from], &adapter.down[..]);
                tensors.insert(name("lora_A.weight"), down);
                tensors.insert(
                    name("lora_B.weight"),
                    (vec![part.to, rank], &adapter.up[..]),
                );
                if adapter.method == Method::Dora {
                    let size = (vec![part.to], &adapter.size[..]);
                    tensors.insert(name("lora_magnitude_vector"), size);
                }
                let about = about.get_or_insert_with(|| Worn {
                    peft_type: "LORA".into(),
                    task_type: "CAUSAL_LM".into(),
                    r: rank,
                    lora_alpha: adapter.scale * rank as f32,
                    use_dora: adapter.method == Method::Dora,
                    use_rslora: false,
                    target_modules: BTreeSet::new(),
                });
                let short = called.rsplit('.').next().unwrap_or(called);
                about.target_modules.insert(short.to_owned());
            }
        }
        about.map(|about| (write(&tensors, &json!({"format": "pt"})), about))
    }

    /// Puts adapters from a file on this model, in place of those it has.
    pub fn wear(&mut self, about: &Worn, tensors: &Tensors) -> PackResult<()> {
        let wrong = |text: String| PackError::invalid(text).at("/inputs/adapter");
        if about.peft_type != "LORA" || about.r == 0 {
            return Err(wrong("this is not a LoRA adapter".into()));
        }
        let rank = about.r;
        let below = if about.use_rslora {
            (rank as f32).sqrt()
        } else {
            rank as f32
        };
        let mut used = 0;
        for (at, layer) in self.layers.iter_mut().enumerate() {
            for (part, called) in layer.parts.iter_mut().zip(PARTS) {
                let name = |kind: &str| format!("{BEFORE}model.layers.{at}.{called}.{kind}");
                part.adapter = None;
                if !tensors.has(&name("lora_A.weight")) {
                    continue;
                }
                let size = if about.use_dora {
                    used += 1;
                    tensors.get(&name("lora_magnitude_vector"), &[part.to])?
                } else {
                    Vec::new()
                };
                used += 2;
                part.adapter = Some(Adapter {
                    method: if about.use_dora {
                        Method::Dora
                    } else {
                        Method::Lora
                    },
                    rank,
                    scale: about.lora_alpha / below,
                    down: tensors.get(&name("lora_A.weight"), &[rank, part.from])?,
                    up: tensors.get(&name("lora_B.weight"), &[part.to, rank])?,
                    size,
                });
            }
        }
        let all = tensors.names().count();
        if used == 0 || used != all {
            let text = format!("the adapter has {all} parts, and {used} of them fit this model");
            return Err(wrong(text));
        }
        Ok(())
    }

    /// Puts all adapters into the weights for good.
    pub fn fold(&mut self) {
        let parts = self.layers.iter_mut().flat_map(|layer| &mut layer.parts);
        parts.for_each(crate::linear::Linear::fold);
    }
}
