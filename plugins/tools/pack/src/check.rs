//! Builds a pack and runs its cases against the result.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use lattice_pack_sdk::testing::{Case, MemoryHost};
use protocol::manifest::PackKind;
use protocol::schema::validate;
use protocol::types::{Outcome, PackResult, Request};

use crate::build::{compile, entry};
use crate::run::{run_native, WasmPack};
use crate::workspace::{crate_name, Pack};
use crate::Result;

/// Checks one pack. Answers the number of cases, or everything that is wrong.
pub fn check(root: &Path, pack: &Pack) -> std::result::Result<usize, Vec<String>> {
    let one = |problem: String| vec![problem];
    check_manifest(pack).map_err(one)?;
    let built = Built::new(root, pack).map_err(one)?;
    let cases = cases(&pack.folder).map_err(one)?;
    if cases.is_empty() {
        return Err(one("`cases` holds no .json file".into()));
    }
    let problems: Vec<String> = cases
        .iter()
        .filter_map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            run_case(&built, pack, path)
                .err()
                .map(|problem| format!("{name}: {problem}"))
        })
        .collect();
    if problems.is_empty() {
        Ok(cases.len())
    } else {
        Err(problems)
    }
}

/// The manifest matches the schema file, and the crate has the name and version it says.
fn check_manifest(pack: &Pack) -> Result<()> {
    let read = |name: &str| {
        std::fs::read_to_string(pack.folder.join(name)).map_err(|error| format!("{name}: {error}"))
    };
    let schema = serde_json::from_str(protocol::PACK_SCHEMA).map_err(|error| error.to_string())?;
    let manifest =
        serde_json::from_str(&read("pack.json")?).map_err(|error| format!("pack.json: {error}"))?;
    validate(&schema, &manifest).map_err(|error| format!("pack.json: {error}"))?;
    let cargo = read("Cargo.toml")?;
    let name = crate_name(&pack.manifest.id);
    for (key, value) in [("name", &name), ("version", &pack.manifest.version)] {
        let expected = format!("{key} = \"{value}\"");
        let package = cargo
            .lines()
            .skip_while(|line| line.trim() != "[package]")
            .skip(1)
            .take_while(|line| !line.starts_with('['));
        if !package.into_iter().any(|line| line.trim() == expected) {
            return Err(format!("Cargo.toml needs `{expected}` to match pack.json"));
        }
    }
    Ok(())
}

fn cases(folder: &Path) -> Result<Vec<PathBuf>> {
    let folder = folder.join("cases");
    let mut found: Vec<PathBuf> = std::fs::read_dir(&folder)
        .map_err(|error| format!("cases: {error}"))?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    found.sort();
    Ok(found)
}

/// A pack that is ready to run.
pub enum Built {
    Wasm(WasmPack),
    Native(PathBuf),
}

impl Built {
    pub fn new(root: &Path, pack: &Pack) -> Result<Self> {
        match pack.manifest.kind {
            PackKind::Wasm => entry(root, pack, None)
                .and_then(|bytes| WasmPack::load(&bytes))
                .map(Self::Wasm),
            PackKind::Native => compile(root, pack, None).map(Self::Native),
        }
    }

    /// Runs one action with the checks that the application makes before and after.
    pub fn run(
        &self,
        host: &Arc<MemoryHost>,
        request: &Request,
        work: &Path,
    ) -> PackResult<Outcome> {
        host.check_request(request)?;
        let shared: Arc<dyn protocol::host::Host + Send + Sync> = Arc::<MemoryHost>::clone(host);
        let outcome = match self {
            Self::Wasm(pack) => pack.run(shared, host.manifest(), request),
            Self::Native(program) => run_native(program, work, &shared, host.manifest(), request),
        }?;
        host.check_result(request, &outcome)?;
        Ok(outcome)
    }
}

fn run_case(built: &Built, pack: &Pack, path: &Path) -> Result<()> {
    let case = Case::load(path)?;
    let folder = path.parent().unwrap_or(&pack.folder);
    let host = Arc::new(case.host(&pack.manifest, folder)?);
    let request = host.request(&case.action, case.input.clone());
    let work = WorkFolder::new()?;
    let result = built.run(&host, &request, &work.0);
    case.compare(&result, folder, &work.0)
}

/// An empty folder that goes away with this value.
pub struct WorkFolder(pub PathBuf);

impl WorkFolder {
    pub fn new() -> Result<Self> {
        static NEXT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let number = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let folder =
            std::env::temp_dir().join(format!("lattice-pack-{}-{number}", std::process::id()));
        std::fs::create_dir(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
        Ok(Self(folder))
    }
}

impl Drop for WorkFolder {
    fn drop(&mut self) {
        drop(std::fs::remove_dir_all(&self.0));
    }
}
