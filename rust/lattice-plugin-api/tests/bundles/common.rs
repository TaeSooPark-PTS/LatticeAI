//! Bundles made from small folders, signed with keys that exist only here.

use std::path::{Path, PathBuf};

use lattice_plugin_api::bundle::{BundleKind, Draft};
use lattice_plugin_api::signature::{Ed25519Signer, Signer, StaticKeys, TrustedKey};
use lattice_plugin_api::store::{PackStore, Place};
use lattice_plugin_api::transparency::LogProof;
use serde_json::{json, Value};

pub type Checked<T = ()> = Result<T, Box<dyn std::error::Error>>;

pub const KEY: [u8; 32] = [5; 32];
pub const TARGET: &str = "x86_64-unknown-linux-gnu";

pub fn signer(seed: u8) -> Ed25519Signer {
    Ed25519Signer::from_seed(&[seed; 32])
}

pub fn trusted(signer: &Ed25519Signer) -> TrustedKey {
    TrustedKey {
        public_key: signer.public_key(),
        publisher: "Tests".into(),
        kinds: vec![BundleKind::Pack, BundleKind::Skill],
        revoked: false,
        needs_log: false,
    }
}

pub fn keys(signer: &Ed25519Signer) -> StaticKeys {
    StaticKeys {
        keys: vec![trusted(signer)],
        ..StaticKeys::default()
    }
}

pub fn manifest(id: &str, version: &str) -> Value {
    json!({
        "schema": "lattice.pack.v1",
        "id": id,
        "version": version,
        "kind": "wasm",
        "protocol": {"major": 3, "minor": 0},
        "name": {"en": format!("Pack {id}"), "ko": format!("팩 {id}")},
        "description": {"en": "Does one thing.", "ko": "한 가지 일을 합니다."},
        "license": "MIT",
        "capabilities": {"graph": true},
        "actions": [{
            "name": "run",
            "title": {"en": "Run", "ko": "실행"},
            "description": {"en": "Runs it.", "ko": "실행합니다."},
            "input": {"type": "object", "additionalProperties": false, "properties": {}},
            "output": {"type": "object", "additionalProperties": false, "properties": {}}
        }]
    })
}

pub struct Workshop {
    pub folder: tempfile::TempDir,
}

impl Workshop {
    pub fn new() -> Checked<Self> {
        Ok(Self {
            folder: tempfile::tempdir()?,
        })
    }

    pub fn source(&self, name: &str, files: &[(&str, &[u8])]) -> Checked<PathBuf> {
        let folder = self.folder.path().join("sources").join(name);
        for (path, bytes) in files {
            let path = folder.join(path);
            std::fs::create_dir_all(path.parent().unwrap_or(&folder))?;
            std::fs::write(path, bytes)?;
        }
        Ok(folder)
    }

    pub fn pack_source(&self, id: &str, version: &str) -> Checked<PathBuf> {
        let json = manifest(id, version).to_string();
        self.source(
            &format!("{id}-{version}"),
            &[
                ("pack.json", json.as_bytes()),
                ("pack.wasm", format!("program {id} {version}").as_bytes()),
            ],
        )
    }

    pub fn write(
        &self,
        draft: Draft,
        signers: &[&dyn Signer],
        log: Option<LogProof>,
    ) -> Checked<PathBuf> {
        let path = self
            .folder
            .path()
            .join(format!("{}.bundle", draft.digest()));
        draft.write(signers, log, std::fs::File::create(&path)?)?;
        Ok(path)
    }

    pub fn pack(&self, id: &str, version: &str, signer: &dyn Signer) -> Checked<PathBuf> {
        let draft = Draft::pack(&self.pack_source(id, version)?)?;
        self.write(draft, &[signer], None)
    }

    pub fn root(&self) -> PathBuf {
        self.folder.path().join("store")
    }

    pub fn store(&self, keys: &StaticKeys) -> Checked<PackStore> {
        let place = Place {
            root: self.root(),
            key: KEY,
            target: TARGET.into(),
        };
        Ok(PackStore::open(place, keys)?)
    }
}

pub fn versions(root: &Path, id: &str) -> Checked<usize> {
    let folder = root.join("packs").join(id).join("versions");
    let mut count = 0;
    for entry in std::fs::read_dir(folder)? {
        count += usize::from(entry?.file_type()?.is_dir());
    }
    Ok(count)
}
