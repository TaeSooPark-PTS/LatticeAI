use std::path::PathBuf;
use std::sync::Mutex;

use lattice_harness_api::{HarnessError, HarnessResult};
use ort::session::{Session, SessionInputValue};

use super::manifest::{mismatch, onnx_error, sha256_file, sha256_hex, Graph, VerifiedModel};
use super::session::{
    extract, open_graph, OutputTensor, ProviderPreference, SessionReport, CPU_PROVIDER,
};

pub type Inputs = Vec<(String, SessionInputValue<'static>)>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GraphSource {
    pub path: PathBuf,
    pub sha256: String,
    pub external: bool,
}

impl GraphSource {
    pub fn of(model: &VerifiedModel, file: &str) -> Self {
        Self {
            path: model.dir.join(file),
            sha256: model
                .manifest
                .digest_of(file)
                .unwrap_or_default()
                .to_string(),
            external: model.has_external_data() || model.manifest.kind.streams_from_disk(),
        }
    }

    pub fn reopen_cpu(&self) -> HarnessResult<(Session, SessionReport)> {
        if self.external {
            let (found, _) = sha256_file(&self.path)?;
            if found != self.sha256 {
                return Err(mismatch(
                    &self.path.display().to_string(),
                    &self.sha256,
                    &found,
                ));
            }
            return open_graph(&Graph::file(self.path.clone()), ProviderPreference::Cpu);
        }
        let bytes = std::fs::read(&self.path)
            .map_err(|error| onnx_error(format!("{}: {error}", self.path.display()), false))?;
        let found = sha256_hex(&bytes);
        if found != self.sha256 {
            return Err(mismatch(
                &self.path.display().to_string(),
                &self.sha256,
                &found,
            ));
        }
        open_graph(
            &Graph {
                bytes: &bytes,
                path: self.path.clone(),
                external: false,
            },
            ProviderPreference::Cpu,
        )
    }
}

struct Slot {
    session: Session,
    report: SessionReport,
}

pub struct OnnxSession {
    slot: Mutex<Slot>,
    source: GraphSource,
}

impl OnnxSession {
    pub fn new(session: Session, report: SessionReport, source: GraphSource) -> Self {
        Self {
            slot: Mutex::new(Slot { session, report }),
            source,
        }
    }

    pub fn report(&self) -> SessionReport {
        self.slot
            .lock()
            .map(|slot| slot.report.clone())
            .unwrap_or(SessionReport {
                provider: CPU_PROVIDER.into(),
                fallback: Some("onnx session lock poisoned".into()),
            })
    }

    pub fn run<B>(&self, build: B, output: &str) -> HarnessResult<OutputTensor>
    where
        B: Fn(&Session) -> HarnessResult<Inputs>,
    {
        let mut slot = self
            .slot
            .lock()
            .map_err(|_| HarnessError::internal("onnx session lock poisoned"))?;
        let first = {
            let inputs = build(&slot.session)?;
            match slot.session.run(inputs) {
                Ok(outputs) => return extract(&outputs, output),
                Err(error) => error.to_string(),
            }
        };
        if slot.report.provider == CPU_PROVIDER {
            return Err(onnx_error(format!("onnx inference: {first}"), false));
        }
        let previous = slot.report.provider.clone();
        let (session, mut report) = self.source.reopen_cpu()?;
        report.fallback = Some(format!("{previous}: inference failed ({first}); using cpu"));
        slot.session = session;
        slot.report = report;
        let inputs = build(&slot.session)?;
        let outputs = slot
            .session
            .run(inputs)
            .map_err(|error| onnx_error(format!("onnx inference: {error}"), false))?;
        extract(&outputs, output)
    }
}
