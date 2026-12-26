use super::*;
use lattice_harness::sandbox::GovernedSandbox;
use lattice_harness_api::{
    code::{ExecRequest, SandboxExecutor, SandboxProfile},
    ids::RunId,
};
use lattice_sandbox::{platform_executor, PlatformExecutor, SandboxConfig};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::Path as FsPath,
};

const UNAVAILABLE: Failure = Failure(Code::SERVICE_UNAVAILABLE, "blender_unavailable");
const VERSION: &str = "5.3.1";
const SETTINGS: &str = "spatial_blender.json";

fn discover() -> Option<(PathBuf, String)> {
    let mut paths = vec![PathBuf::from(
        "/Applications/Blender.app/Contents/MacOS/Blender",
    )];
    if let Some(home) = std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    {
        paths.push(home.join("Applications/Blender.app/Contents/MacOS/Blender"));
    }
    paths.push("/usr/bin/blender".into());
    paths.into_iter().find_map(|path| {
        if path.canonicalize().ok()? != path || !path.is_file() {
            return None;
        }
        if path.ends_with("Contents/MacOS/Blender") {
            let plist = fs::read_to_string(path.parent()?.parent()?.join("Info.plist")).ok()?;
            let (_, version) = plist.split_once("<key>CFBundleShortVersionString</key>")?;
            if !version
                .trim_start()
                .starts_with(&format!("<string>{VERSION}</string>"))
            {
                return None;
            }
        }
        let mut file = fs::File::open(&path).ok()?;
        let mut magic = [0; 4];
        file.read_exact(&mut magic).ok()?;
        if !matches!(
            magic,
            [0x7f, 69, 76, 70]
                | [0xcf, 0xfa, 0xed, 0xfe]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xca, 0xfe, 0xba, 0xbf]
        ) {
            return None;
        }
        let mut digest = Sha256::new();
        digest.update(magic);
        let mut block = [0; 65536];
        loop {
            let n = file.read(&mut block).ok()?;
            if n == 0 {
                break;
            }
            digest.update(&block[..n]);
        }
        Some((path, hex_lower(&digest.finalize())))
    })
}

fn sandbox(dir: &FsPath) -> GovernedSandbox<PlatformExecutor> {
    GovernedSandbox::new(platform_executor(SandboxConfig::new(dir)))
}
fn profile(work: &FsPath, binary: &FsPath) -> SandboxProfile {
    let root = work.to_string_lossy().to_string();
    let mut p = SandboxProfile::workspace_default(&root);
    p.allow_subprocess = false;
    p.limits.wall_ms = 120000;
    p.limits.cpu_seconds = 120;
    p.limits.max_file_bytes = LIMIT;
    p.limits.memory_mb = 4096;
    for k in [
        "TMPDIR",
        "TMP",
        "TEMP",
        "HOME",
        "BLENDER_USER_CONFIG",
        "BLENDER_USER_SCRIPTS",
    ] {
        p.env.insert(k.into(), root.clone());
    }
    if let Some(contents) = binary
        .parent()
        .and_then(FsPath::parent)
        .filter(|p| p.ends_with("Contents"))
    {
        p.read_roots.push(contents.to_string_lossy().into_owned());
    }
    p
}

pub(super) struct Bridge {
    binary: Option<PathBuf>,
    pub hash: Option<String>,
    pub approved: bool,
    enabled: bool,
    enforced: bool,
}
impl Bridge {
    pub async fn inspect(dir: &FsPath) -> Api<Self> {
        let found = lattice_base::resource::tasks::spawn_cpu(
            "spatial-discovery",
            lattice_base::resource::WorkClass::Foreground,
            discover,
        )
        .await
        .map_err(|_| INTERNAL)?;
        let (binary, hash) = found.unzip();
        let saved: Value = fs::read(dir.join(SETTINGS))
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let enabled = saved["enabled"].as_bool().unwrap_or_else(|| {
            std::env::var("LATTICEAI_SPATIAL_BLENDER_EXPORT").as_deref() == Ok("1")
        });
        let approved = hash.is_some() && saved["binary_sha256"].as_str() == hash.as_deref();
        let enforced = binary.as_ref().is_some_and(|b| {
            sandbox(dir).preflight(&profile(dir, b)).is_ok()
                && (!cfg!(target_os = "macos") || FsPath::new("/usr/bin/sandbox-exec").is_file())
        });
        Ok(Self {
            binary,
            hash,
            approved,
            enabled,
            enforced,
        })
    }
    pub fn require(&self) -> Api<&str> {
        if !self.enabled || !self.enforced {
            return Err(UNAVAILABLE);
        }
        self.hash.as_deref().ok_or(UNAVAILABLE)
    }
    fn view(&self) -> Value {
        let state = if self.binary.is_none() {
            "not_installed"
        } else if !self.enabled {
            "disabled"
        } else if !self.enforced {
            "sandbox_unavailable"
        } else if !self.approved {
            "waiting_approval"
        } else {
            "ready"
        };
        json!({"available":self.binary.is_some(),"enabled":self.enabled,"state":state,"version":self.binary.as_ref().map(|_|VERSION),"binary_sha256":self.hash,"approved":self.approved,"sandbox_enforced":self.enforced})
    }
}

pub(super) async fn capabilities(a: Access) -> Api<Json<Value>> {
    Ok(Json(
        json!({"glb":true,"limits":{"max_nodes":500,"max_edges":1500,"timeout_s":120,"max_artifact_bytes":LIMIT},"blender":Bridge::inspect(&a.dir).await?.view()}),
    ))
}
#[derive(Deserialize)]
pub(super) struct Pin {
    binary_sha256: String,
    enabled: Option<bool>,
}
pub(super) async fn pin(a: Access, Json(input): Json<Pin>) -> Api<Json<Value>> {
    if !a.owner {
        return Err(DENIED);
    }
    let mut b = Bridge::inspect(&a.dir).await?;
    if b.hash.as_deref() != Some(&input.binary_sha256) {
        return Err(Failure(Code::CONFLICT, "binary_mismatch"));
    }
    b.enabled = input.enabled.unwrap_or(b.enabled);
    b.approved = true;
    let mut tmp = tempfile::NamedTempFile::new_in(&a.dir)?;
    tmp.write_all(
        json!({"enabled":b.enabled,"binary_sha256":b.hash})
            .to_string()
            .as_bytes(),
    )?;
    tmp.persist(a.dir.join(SETTINGS)).map_err(|_| INTERNAL)?;
    Ok(Json(b.view()))
}

pub(super) fn is_benign_kernel_probe(entry: &str) -> bool {
    let Some((_, tail)) = entry.split_once(" deny(") else {
        return false;
    };
    let Some((_, rule)) = tail.split_once(") ") else {
        return false;
    };
    rule.starts_with("mach-lookup com.apple.")
        || rule.starts_with("system-info ")
        || rule.starts_with("iokit-open-user-client ")
        || rule == "file-read-data /Applications/Blender.app"
        || rule == "file-read-data /Library/Preferences/.GlobalPreferences.plist"
        || rule == "file-read-metadata /private/var/db/.AppleSetupDone"
}

pub(super) async fn convert(
    dir: &FsPath,
    id: &str,
    hash: &str,
    glb: Vec<u8>,
) -> Api<(Vec<u8>, String)> {
    let temp = tempfile::tempdir()?;
    let work = temp.path().canonicalize()?;
    fs::write(work.join("graph.glb"), glb)?;
    fs::write(
        work.join("export_graph.py"),
        include_str!("export_graph.py"),
    )?;
    let bridge = Bridge::inspect(dir).await?;
    if bridge.require()? != hash || !bridge.approved {
        return Err(DENIED);
    }
    let binary = bridge.binary.ok_or(UNAVAILABLE)?;
    let result = sandbox(dir)
        .execute(ExecRequest {
            run_id: RunId::new(id),
            program: binary.to_string_lossy().into_owned(),
            cwd: work.to_string_lossy().into_owned(),
            args: [
                "--background",
                "--factory-startup",
                "--disable-autoexec",
                "--offline-mode",
                "--python-exit-code",
                "1",
                "--python",
                "export_graph.py",
            ]
            .map(String::from)
            .to_vec(),
            stdin: None,
            profile: profile(&work, &binary),
        })
        .await
        .map_err(|_| UNAVAILABLE)?;
    let blocking = result
        .sandbox_violations
        .iter()
        .any(|entry| !is_benign_kernel_probe(entry));
    if result.exit_code != 0
        || result.timed_out
        || result.memory_exceeded
        || !result.isolation.unmet().is_empty()
        || blocking
    {
        return Err(Failure(Code::BAD_GATEWAY, "blender_failed"));
    }
    let out = work.join("graph.blend");
    let meta = out.symlink_metadata()?;
    if !meta.is_file() || meta.len() > LIMIT {
        return Err(INTERNAL);
    }
    let bytes = fs::read(out)?;
    if !bytes.starts_with(b"BLENDER") && !bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        return Err(INTERNAL);
    }
    Ok((
        bytes,
        json!({
            "isolation": result.isolation,
            "wall_ms": result.wall_ms,
            "binary_sha256": hash,
            "blocked_probes": result.sandbox_violations.len(),
        })
        .to_string(),
    ))
}
