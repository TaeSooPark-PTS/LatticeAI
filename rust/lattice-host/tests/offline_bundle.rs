//! Models, packs and data from a signed folder, installed with the shipped program into a host
//! that may reach nobody.

use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use lattice_plugin_api::bundle::Draft;
use lattice_plugin_api::signature::{Ed25519Signer, Signer};
use serde_json::{json, Value};

const CONTRACT: &str = include_str!("../../fixtures/openapi/offline_bundle.json");
const PROGRAM: &str = env!("CARGO_BIN_EXE_lattice-host");
const REVISION: &str = "0123456789abcdef0123456789abcdef01234567";

struct Host {
    child: Child,
    port: u16,
    folder: tempfile::TempDir,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Host {
    fn start() -> Self {
        let folder = tempfile::tempdir().unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        let mut command = Command::new(PROGRAM);
        command
            .args([
                "--no-spawn",
                "--port",
                &port.to_string(),
                "--worker-port",
                "1",
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        let child = isolated(&mut command, folder.path()).spawn().unwrap();
        let host = Self {
            child,
            port,
            folder,
        };
        for _ in 0..400 {
            if host.ltcai(&["bundle"]).0 {
                return host;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("the host never answered: {}", host.ltcai(&["bundle"]).2);
    }

    /// Runs the command line of the product. Answers whether it worked, its JSON and its errors.
    fn ltcai(&self, words: &[&str]) -> (bool, Value, String) {
        let mut command = Command::new(PROGRAM);
        command.args(words);
        if words[0] != "x" {
            command.args(["--port", &self.port.to_string()]);
        }
        let output = isolated(&mut command, self.folder.path()).output().unwrap();
        (
            output.status.success(),
            serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    fn path(&self, name: &str) -> String {
        self.folder.path().join(name).display().to_string()
    }

    fn write(&self, name: &str, content: impl AsRef<[u8]>) -> String {
        let path = self.folder.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
        self.path(name)
    }

    fn audited(&self) -> String {
        self.ltcai(&["bundle"]);
        std::fs::read_dir(self.folder.path().join("data"))
            .unwrap()
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().contains("audit"))
            .map(|entry| {
                String::from_utf8_lossy(&std::fs::read(entry.path()).unwrap_or_default())
                    .into_owned()
            })
            .collect()
    }
}

fn isolated<'a>(command: &'a mut Command, folder: &Path) -> &'a mut Command {
    command
        .env("HOME", folder.join("home"))
        .env("LATTICEAI_DATA_DIR", folder.join("data"))
        .env("LATTICEAI_AGENT_ROOT", folder.join("agent"))
        .env("LATTICEAI_HOST_DISCOVERY", folder.join("host.json"))
        .env("LATTICEAI_NETWORK_MODE", "sovereign")
        .env_remove("LATTICEAI_ORG_KEY")
        .env_remove("LATTICEAI_API_TOKEN")
        .env_remove("LATTICEAI_LOCAL_TOKEN")
}

fn pack(folder: &Path, signer: &Ed25519Signer) -> Vec<u8> {
    let programs = folder.join("bin").join(lattice_packs::packs::own_target());
    std::fs::create_dir_all(&programs).unwrap();
    let program = format!("quiet{}", std::env::consts::EXE_SUFFIX);
    std::fs::write(programs.join(program), b"#!/bin/sh\n").unwrap();
    let text = |en: &str| json!({"en": en, "ko": en});
    let manifest = json!({
        "schema": "lattice.pack.v1", "id": "quiet", "version": "1.0.0", "kind": "native",
        "pool": "data", "protocol": {"major": 3, "minor": 0}, "name": text("Quiet"),
        "description": text("Says nothing."), "license": "MIT",
        "limits": {"memory_mib": 64, "timeout_ms": 1000, "output_mib": 1},
        "capabilities": {"graph": true},
        "actions": [{
            "name": "wait", "title": text("Wait"), "description": text("Waits."),
            "input": {"type": "object", "additionalProperties": false, "properties": {}},
            "output": {"type": "object", "additionalProperties": false, "properties": {}}
        }]
    });
    std::fs::write(folder.join("pack.json"), manifest.to_string()).unwrap();
    let mut file = std::io::Cursor::new(Vec::new());
    Draft::pack(folder)
        .unwrap()
        .write(&[signer], None, &mut file)
        .unwrap();
    file.into_inner()
}

#[test]
fn the_contract_names_every_route() {
    let contract: Value = serde_json::from_str(CONTRACT).unwrap();
    let written: Vec<_> = contract["operation_order"]
        .as_array()
        .unwrap()
        .iter()
        .map(|operation| operation.as_str().unwrap().to_owned())
        .collect();
    let mounted: Vec<_> = lattice_host::gateway::offline_bundle::MOUNTED
        .iter()
        .map(|(method, path)| format!("{method} {path}"))
        .collect();
    assert_eq!(written, mounted);
}

#[test]
fn a_machine_without_a_network_takes_a_signed_folder_and_nothing_else() {
    let host = Host::start();
    let (_, before, _) = host.ltcai(&["bundle"]);
    assert_eq!(before["network"]["profile"], "environment", "{before}");
    assert_eq!(before["network"]["outside_allowed"], false);
    assert_eq!(before["install"]["state"], "idle");

    let key = host.path("acme.key");
    let (made, public, why) = host.ltcai(&["org", "keygen", "acme", &key]);
    assert!(made, "{why}");
    assert!(
        !host.ltcai(&["org", "keygen", "acme", &key]).0,
        "a key is never overwritten"
    );
    let public = host.write("acme.pub.json", public.to_string());

    let signer = Ed25519Signer::from_seed(&[3; 32]);
    let model = host.write("tiny/model.gguf", b"GGUF-tiny");
    let source = Path::new(&model).parent().unwrap().display().to_string();
    let draft = tempfile::tempdir().unwrap();
    let pack = host.write("quiet.latticepack", pack(draft.path(), &signer));
    let voice = host.write("voice.onnx", b"voice");
    let installer = host.write("LatticeAI.deb", b"installer");
    let full = json!({
        "name": "January",
        "models": [{"repo": "org/tiny", "revision": REVISION, "folder": source}],
        "packs": [pack],
        "data": [{"path": voice, "to": "speech/tts/voice.onnx"}],
        "other": [installer],
    });
    let contents = host.write("contents.json", full.to_string());
    let bundle = host.path("january");
    let (made, answer, why) = host.ltcai(&["bundle", "create", &contents, &bundle, "--key", &key]);
    assert!(made, "{why}");
    assert_eq!(answer["files"], 4);
    let (fine, _, why) = host.ltcai(&["bundle", "verify", &bundle, "--public-key", &public]);
    assert!(fine, "{why}");

    let (taken, _, why) = host.ltcai(&["bundle", "install", &bundle]);
    assert!(!taken && why.contains("public key"), "{why}");
    let home = host.folder.path().join("home");
    let voice = host.folder.path().join("data/speech/tts/voice.onnx");
    let (taken, _, why) = host.ltcai(&["bundle", "install", &bundle, "--public-key", &public]);
    assert!(
        !taken && why.contains("quiet"),
        "nobody trusts the publisher of the pack yet: {why}"
    );

    let trusted: String = signer
        .public_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    let found: Value =
        serde_json::from_slice(&std::fs::read(host.folder.path().join("host.json")).unwrap())
            .unwrap();
    let status = tokio::runtime::Runtime::new().unwrap().block_on(async {
        reqwest::Client::builder()
            .no_proxy()
            .build()
            .unwrap()
            .post(format!("http://127.0.0.1:{}/api/packs/keys", host.port))
            .bearer_auth(found["token"].as_str().unwrap())
            .header("content-type", "application/json")
            .body(json!({"public_key": trusted, "publisher": "Quiet"}).to_string())
            .send()
            .await
            .unwrap()
            .status()
    });
    assert!(status.is_success(), "{status}");

    let (taken, answer, why) = host.ltcai(&["bundle", "install", &bundle]);
    assert!(taken, "{why}");
    let installed = &answer["install"]["installed"];
    assert_eq!(installed["models"][0]["repo"], "org/tiny", "{answer}");
    assert_eq!(installed["packs"][0]["id"], "quiet");
    assert_eq!(std::fs::read(&voice).unwrap(), b"voice");
    assert_eq!(installed["only_checked"][0]["name"], "LatticeAI.deb");
    let found = walk(&home, "model.gguf");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(std::fs::read(&found[0]).unwrap(), b"GGUF-tiny");
    assert!(host.audited().contains("offline_bundle_installed"));

    let sum = answer_sum(&bundle, b"voice");
    std::fs::write(&sum, b"VOICE").unwrap();
    let (taken, _, why) = host.ltcai(&["bundle", "install", &bundle]);
    assert!(!taken && why.contains("voice.onnx"), "{why}");
    assert_eq!(
        std::fs::read(&voice).unwrap(),
        b"voice",
        "the old one stays"
    );
    assert!(walk(host.folder.path(), ".arriving").is_empty());
    assert!(
        !host
            .ltcai(&["bundle", "verify", &bundle, "--public-key", &public])
            .0
    );
    std::fs::write(&sum, b"voice").unwrap();

    let other = host.path("other.key");
    let (_, theirs, _) = host.ltcai(&["org", "keygen", "acme", &other]);
    let theirs = host.write("other.pub.json", theirs.to_string());
    let forged = host.path("forged");
    let (made, _, why) = host.ltcai(&["bundle", "create", &contents, &forged, "--key", &other]);
    assert!(made, "{why}");
    let (taken, _, why) = host.ltcai(&["bundle", "install", &forged]);
    assert!(!taken, "{why}");
    let (taken, _, why) = host.ltcai(&["bundle", "install", &forged, "--public-key", &theirs]);
    assert!(!taken && why.contains("another key"), "{why}");
}

fn answer_sum(bundle: &str, content: &[u8]) -> std::path::PathBuf {
    let sum = lattice_plugin_api::checksum::Checksum::of(content);
    Path::new(bundle).join("files").join(sum.to_string())
}

fn walk(folder: &Path, end: &str) -> Vec<std::path::PathBuf> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(walk(&path, end));
        } else if path.to_string_lossy().ends_with(end) {
            found.push(path);
        }
    }
    found
}
