use std::sync::OnceLock;

use lattice_harness_api::{HarnessError, HarnessResult};
use ort::environment::Environment;
use ort::ep::ExecutionProviderDispatch;
use ort::session::builder::{AutoDevicePolicy, SessionBuilder};
use ort::session::{Session, SessionInputValue};
use ort::value::{Tensor, TensorElementType};
use serde::{Deserialize, Serialize};
use tokenizers::{EncodeInput, PaddingParams, PaddingStrategy, Tokenizer, TruncationParams};

use super::manifest::{onnx_error, Graph, VerifiedModel};
use super::resilient::{Inputs, OnnxSession};

pub const CPU_PROVIDER: &str = "cpu";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderPreference {
    #[default]
    Auto,
    Cpu,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionReport {
    pub provider: String,
    pub fallback: Option<String>,
}

static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();

fn environment() -> HarnessResult<Environment> {
    ENVIRONMENT
        .get_or_init(|| {
            ort::init()
                .with_name("lattice-rag")
                .build()
                .map_err(|error| error.to_string())
        })
        .clone()
        .map_err(|detail| onnx_error(format!("onnx runtime unavailable: {detail}"), false))
}

#[cfg(target_os = "macos")]
fn accelerator() -> Option<(&'static str, ExecutionProviderDispatch)> {
    Some((
        "coreml",
        ort::ep::CoreML::default().build().error_on_failure(),
    ))
}

#[cfg(windows)]
fn accelerator() -> Option<(&'static str, ExecutionProviderDispatch)> {
    Some((
        "directml",
        ort::ep::DirectML::default().build().error_on_failure(),
    ))
}

#[cfg(not(any(target_os = "macos", windows)))]
fn accelerator() -> Option<(&'static str, ExecutionProviderDispatch)> {
    None
}

fn commit(mut builder: SessionBuilder, graph: &Graph<'_>) -> Result<Session, String> {
    let committed = if graph.external {
        builder.commit_from_file(&graph.path)
    } else {
        builder.commit_from_memory(graph.bytes)
    };
    committed.map_err(|error| error.to_string())
}

fn apply_governed_threads(builder: SessionBuilder) -> Result<SessionBuilder, String> {
    let plan = lattice_base::resource::CpuGovernor::process().plan();
    builder
        .with_intra_threads(plan.onnx_intra_idle.max(1))
        .map_err(|error| error.to_string())?
        .with_inter_threads(plan.onnx_inter.max(1))
        .map_err(|error| error.to_string())
}

fn accelerated(
    environment: &Environment,
    provider: ExecutionProviderDispatch,
    graph: &Graph<'_>,
) -> Result<Session, String> {
    let builder = Session::builder(environment).map_err(|error| error.to_string())?;
    let builder = apply_governed_threads(builder)?;
    let builder = builder
        .with_execution_providers([provider])
        .map_err(|error| error.to_string())?;
    commit(builder, graph)
}

pub fn open_session(
    model: &VerifiedModel,
    preference: ProviderPreference,
) -> HarnessResult<(Session, SessionReport)> {
    open_graph(&model.graph(), preference)
}

pub fn open_graph(
    graph: &Graph<'_>,
    preference: ProviderPreference,
) -> HarnessResult<(Session, SessionReport)> {
    let environment = environment()?;
    let mut fallback = None;
    if preference == ProviderPreference::Auto {
        if let Some((name, provider)) = accelerator() {
            match accelerated(&environment, provider, graph) {
                Ok(session) => {
                    return Ok((
                        session,
                        SessionReport {
                            provider: name.to_string(),
                            fallback: None,
                        },
                    ))
                }
                Err(detail) => fallback = Some(format!("{name}: {detail}")),
            }
        }
    }
    let builder = Session::builder(&environment)
        .map_err(|error| onnx_error(format!("onnx session builder: {error}"), false))?;
    let builder = apply_governed_threads(builder)
        .map_err(|error| onnx_error(format!("onnx thread governor: {error}"), false))?
        .with_auto_device(AutoDevicePolicy::PreferCPU)
        .map_err(|error| onnx_error(format!("onnx cpu device policy: {error}"), false))?;
    let session = commit(builder, graph)
        .map_err(|detail| onnx_error(format!("onnx session: {detail}"), false))?;
    Ok((
        session,
        SessionReport {
            provider: CPU_PROVIDER.to_string(),
            fallback,
        },
    ))
}

pub fn prepare_tokenizer(bytes: &[u8], max_length: usize) -> HarnessResult<Tokenizer> {
    let mut tokenizer = Tokenizer::from_bytes(bytes)
        .map_err(|error| onnx_error(format!("tokenizer.json: {error}"), false))?;
    let padding = tokenizer.get_padding().cloned().unwrap_or_default();
    tokenizer
        .with_truncation(Some(TruncationParams {
            max_length,
            ..TruncationParams::default()
        }))
        .map_err(|error| onnx_error(format!("tokenizer truncation: {error}"), false))?;
    tokenizer.with_padding(Some(PaddingParams {
        strategy: PaddingStrategy::BatchLongest,
        ..padding
    }));
    Ok(tokenizer)
}

pub fn pick_output(
    session: &Session,
    declared: Option<&str>,
    preferred: &[&str],
) -> HarnessResult<String> {
    let names: Vec<&str> = session
        .outputs()
        .iter()
        .map(|outlet| outlet.name())
        .collect();
    if let Some(declared) = declared {
        return names
            .iter()
            .find(|name| **name == declared)
            .map(|name| name.to_string())
            .ok_or_else(|| onnx_error(format!("model has no output named {declared}"), false));
    }
    preferred
        .iter()
        .find(|candidate| names.contains(candidate))
        .or_else(|| names.first())
        .map(|name| name.to_string())
        .ok_or_else(|| onnx_error("model declares no outputs", false))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    pub batch: usize,
    pub seq: usize,
    pub ids: Vec<i64>,
    pub mask: Vec<i64>,
    pub types: Vec<i64>,
}

pub fn encode<'s>(tokenizer: &Tokenizer, inputs: Vec<EncodeInput<'s>>) -> HarnessResult<Encoded> {
    let batch = inputs.len();
    let encodings = tokenizer
        .encode_batch(inputs, true)
        .map_err(|error| onnx_error(format!("tokenize: {error}"), false))?;
    let seq = encodings
        .iter()
        .map(|encoding| encoding.get_ids().len())
        .max()
        .unwrap_or(0);
    let mut encoded = Encoded {
        batch,
        seq,
        ids: Vec::with_capacity(batch * seq),
        mask: Vec::with_capacity(batch * seq),
        types: Vec::with_capacity(batch * seq),
    };
    for encoding in &encodings {
        let ids = encoding.get_ids();
        let mask = encoding.get_attention_mask();
        let types = encoding.get_type_ids();
        for position in 0..seq {
            encoded
                .ids
                .push(ids.get(position).copied().map_or(0, i64::from));
            encoded
                .mask
                .push(mask.get(position).copied().map_or(0, i64::from));
            encoded
                .types
                .push(types.get(position).copied().map_or(0, i64::from));
        }
    }
    Ok(encoded)
}

#[derive(Debug, Clone, PartialEq)]
pub struct OutputTensor {
    pub shape: Vec<i64>,
    pub data: Vec<f32>,
}

fn tensor(encoded: &Encoded, values: &[i64]) -> HarnessResult<SessionInputValue<'static>> {
    let tensor = Tensor::from_array(([encoded.batch, encoded.seq], values.to_vec()))
        .map_err(|error| onnx_error(format!("input tensor: {error}"), false))?;
    Ok(SessionInputValue::from(tensor))
}

pub fn extract(
    outputs: &ort::session::SessionOutputs<'_>,
    output: &str,
) -> HarnessResult<OutputTensor> {
    let value = outputs
        .get(output)
        .ok_or_else(|| onnx_error(format!("onnx output {output} missing"), false))?;
    let (shape, data) = value
        .try_extract_tensor::<f32>()
        .map_err(|error| onnx_error(format!("onnx output {output}: {error}"), false))?;
    Ok(OutputTensor {
        shape: shape.to_vec(),
        data: data.to_vec(),
    })
}

pub fn run_pixels(
    session: &OnnxSession,
    input: &str,
    shape: [usize; 4],
    pixels: Vec<f32>,
    output: &str,
) -> HarnessResult<OutputTensor> {
    session.run(
        |_| {
            let tensor = Tensor::from_array((shape, pixels.clone()))
                .map_err(|error| onnx_error(format!("pixel tensor: {error}"), false))?;
            Ok(vec![(input.to_string(), SessionInputValue::from(tensor))])
        },
        output,
    )
}

pub fn run(session: &OnnxSession, encoded: &Encoded, output: &str) -> HarnessResult<OutputTensor> {
    session.run(|raw| token_inputs(raw, encoded), output)
}

fn token_inputs(session: &Session, encoded: &Encoded) -> HarnessResult<Inputs> {
    let mut inputs: Inputs = Vec::new();
    for outlet in session.inputs() {
        let name = outlet.name().to_string();
        let values = match name.as_str() {
            "input_ids" => &encoded.ids,
            "attention_mask" => &encoded.mask,
            "token_type_ids" => &encoded.types,
            other => {
                return Err(HarnessError::unsupported(format!(
                "onnx model input {other} is not one of input_ids, attention_mask, token_type_ids"
            )))
            }
        };
        inputs.push((name, tensor(encoded, values)?));
    }
    Ok(inputs)
}

pub fn input_names(session: &Session) -> Vec<String> {
    session
        .inputs()
        .iter()
        .map(|outlet| outlet.name().to_string())
        .collect()
}

pub fn input_type(session: &Session, name: &str) -> Option<TensorElementType> {
    session
        .inputs()
        .iter()
        .find(|outlet| outlet.name() == name)
        .and_then(|outlet| outlet.dtype().tensor_type())
}

pub fn input_rank(session: &Session, name: &str) -> Option<usize> {
    session
        .inputs()
        .iter()
        .find(|outlet| outlet.name() == name)
        .and_then(|outlet| outlet.dtype().tensor_shape().map(|shape| shape.len()))
}

pub fn integer_input(
    shape: Vec<usize>,
    values: &[i64],
    ty: Option<TensorElementType>,
) -> HarnessResult<SessionInputValue<'static>> {
    match ty {
        Some(TensorElementType::Int32) => {
            let narrowed: Vec<i32> = values
                .iter()
                .map(|value| i32::try_from(*value).unwrap_or(i32::MAX))
                .collect();
            Tensor::from_array((shape, narrowed))
                .map(SessionInputValue::from)
                .map_err(|error| onnx_error(format!("int32 tensor: {error}"), false))
        }
        Some(TensorElementType::Float32) => {
            let floats: Vec<f32> = values.iter().map(|value| *value as f32).collect();
            float_input(shape, floats)
        }
        Some(TensorElementType::Int64) | None => Tensor::from_array((shape, values.to_vec()))
            .map(SessionInputValue::from)
            .map_err(|error| onnx_error(format!("int64 tensor: {error}"), false)),
        Some(other) => Err(onnx_error(
            format!("unsupported integer input type {other:?}; export the model with int64 or int32 inputs"),
            false,
        )),
    }
}

pub fn float_input(
    shape: Vec<usize>,
    values: Vec<f32>,
) -> HarnessResult<SessionInputValue<'static>> {
    Tensor::from_array((shape, values))
        .map(SessionInputValue::from)
        .map_err(|error| onnx_error(format!("float tensor: {error}"), false))
}

pub fn require_float(session: &Session, name: &str) -> HarnessResult<()> {
    match input_type(session, name) {
        Some(TensorElementType::Float32) | None => Ok(()),
        Some(other) => Err(onnx_error(
            format!("input {name} is {other:?}; only float32 graphs are supported"),
            false,
        )),
    }
}

pub fn run_inputs<B>(session: &OnnxSession, build: B, output: &str) -> HarnessResult<OutputTensor>
where
    B: Fn() -> HarnessResult<Inputs>,
{
    session.run(|_| build(), output)
}

pub fn shape_usize(shape: &[i64]) -> Vec<usize> {
    shape
        .iter()
        .map(|value| usize::try_from(*value).unwrap_or(0))
        .collect()
}
