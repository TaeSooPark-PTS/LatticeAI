//! Models that packs run in the inference process of the application.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::STANDARD;
use base64::Engine as _;
use lattice_inferd::tasks::{task, Block, Element, Run};
use lattice_plugin_api::types::{
    Bytes, Content, ErrorCode, InferenceRequest, PackError, PackResult, Tensor, TensorElement,
};
use serde_json::{json, Value};
use tokio::sync::Mutex;

use crate::gateway::speech::engine::{Connector, Engine, SpeechProgram};
use crate::gateway::speech::folder;

/// Longest wait for one answer, the time to load the model included.
const PATIENCE: Duration = Duration::from_secs(120);

/// One process for all packs, apart from the ones that listen and speak.
#[derive(Clone)]
pub struct PackModels(Arc<Mutex<Engine>>);

impl PackModels {
    pub fn installed(data_dir: &Path) -> Self {
        Self::with_connector(Arc::new(SpeechProgram::installed(folder(data_dir))))
    }

    pub fn with_connector(connector: Arc<dyn Connector>) -> Self {
        Self(Arc::new(Mutex::new(Engine::new(connector))))
    }

    /// Runs a model for one person. `domain` keeps what is loaded for others apart.
    pub async fn run(&self, domain: &str, request: &InferenceRequest) -> PackResult<Vec<Tensor>> {
        if task(&request.model).is_none() {
            return Err(PackError::new(
                ErrorCode::Unavailable,
                format!("this application has no model `{}`", request.model),
            ));
        }
        let run = Run {
            domain: domain.into(),
            task: request.model.clone(),
            inputs: request
                .inputs
                .iter()
                .map(block)
                .collect::<PackResult<_>>()?,
        };
        let mut engine = self.0.lock().await;
        let answer = tokio::time::timeout(PATIENCE, ask(&mut engine, &run)).await;
        match answer {
            Ok(answer) => answer,
            Err(_) => {
                engine.end();
                Err(PackError::new(
                    ErrorCode::TimedOut,
                    "the model took too long",
                ))
            }
        }
    }
}

fn unavailable(error: impl std::fmt::Display) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

async fn ask(engine: &mut Engine, run: &Run) -> PackResult<Vec<Tensor>> {
    // WHY: the process ends by itself when it is idle, so the first call after that finds it gone.
    for last in [false, true] {
        let id = match engine.call("run", json!(run)).await {
            Ok(id) => id,
            Err(error) if last => return Err(unavailable(error)),
            Err(_) => {
                engine.end();
                continue;
            }
        };
        while let Some(frame) = engine.frame().await {
            if frame["id"] == json!(id) {
                return answer(frame);
            }
        }
    }
    Err(unavailable("the inference process ended"))
}

fn answer(mut frame: Value) -> PackResult<Vec<Tensor>> {
    if let Some(error) = frame["error"].as_str() {
        return Err(unavailable(error));
    }
    let blocks: Vec<Block> = serde_json::from_value(frame["result"].take())
        .map_err(|error| PackError::internal(error.to_string()))?;
    blocks.into_iter().map(tensor).collect()
}

fn block(tensor: &Tensor) -> PackResult<Block> {
    let element = match tensor.element {
        TensorElement::F32 => Element::F32,
        TensorElement::I64 => Element::I64,
        TensorElement::U8 => Element::U8,
        _ => return Err(PackError::invalid("a model takes F32 and I64 tensors")),
    };
    let Content::Inline(Bytes(bytes)) = &tensor.data else {
        return Err(PackError::invalid("a tensor has to be sent inline"));
    };
    Ok(Block {
        name: tensor.name.clone(),
        element,
        shape: tensor.shape.clone(),
        data: STANDARD.encode(bytes),
    })
}

fn tensor(block: Block) -> PackResult<Tensor> {
    let bytes = STANDARD
        .decode(&block.data)
        .map_err(|error| PackError::internal(error.to_string()))?;
    Ok(Tensor {
        name: block.name,
        element: match block.element {
            Element::F32 => TensorElement::F32,
            Element::I64 => TensorElement::I64,
            Element::U8 => TensorElement::U8,
        },
        shape: block.shape,
        data: Content::Inline(Bytes(bytes)),
    })
}
