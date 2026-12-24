//! The reviewed tables that are installed beside the control helper.

use std::path::Path;

use lattice_control_core::guardrail::{
    AppGuardrailPack, GuardrailPacks, PackFault, PackVerifier, SignedPack,
};
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::signature::{is_valid, key_id};

/// Folder beside the helper that holds the tables, one JSON file each.
pub const FOLDER: &str = "guardrails";
/// Public key of this release, as 64 hexadecimal digits.
const RELEASE_KEY: Option<&str> = option_env!("LATTICE_PACKS_PUBLIC_KEY");

/// Accepts what the key of one publisher signed.
#[derive(Debug, Clone, Copy)]
pub struct Publisher(pub [u8; 32]);

impl Publisher {
    /// The key this program was built with.
    pub fn of_this_release() -> Option<Self> {
        RELEASE_KEY.and_then(Checksum::parse).map(|key| Self(key.0))
    }
}

impl PackVerifier for Publisher {
    fn verify(&self, id: &str, message: &[u8; 32], signature: &[u8; 64]) -> bool {
        id == key_id(&self.0).to_string() && is_valid(&self.0, message, signature)
    }
}

fn open(file: &Path, publisher: &Publisher) -> Result<AppGuardrailPack, String> {
    let text = std::fs::read(file).map_err(|error| error.to_string())?;
    let signed: SignedPack = serde_json::from_slice(&text).map_err(|error| error.to_string())?;
    AppGuardrailPack::open(&signed, publisher).map_err(|fault| format!("{fault:?}"))
}

/// Reads every table in `folder` that `publisher` signed.
///
/// One that cannot be used is named and left out, which only means that a
/// person decides about the controls it lists.
pub fn installed(folder: &Path, publisher: Option<Publisher>) -> GuardrailPacks {
    let mut packs = GuardrailPacks::default();
    let (Some(publisher), Ok(files)) = (publisher, std::fs::read_dir(folder)) else {
        return packs;
    };
    let mut files: Vec<_> = files.flatten().map(|entry| entry.path()).collect();
    files.sort();
    for file in files
        .iter()
        .filter(|file| file.extension().is_some_and(|kind| kind == "json"))
    {
        let added = open(file, &publisher).and_then(|pack| {
            packs
                .install(pack)
                .map_err(|fault: PackFault| format!("{fault:?}"))
        });
        if let Err(why) = added {
            eprintln!(
                "lattice-control: {} is not used: {why}",
                file.file_name().unwrap_or_default().to_string_lossy()
            );
        }
    }
    packs
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_control_core::guardrail::{ActionEffect, ElementKey};
    use lattice_plugin_api::signature::{Ed25519Signer, Signer};

    const PAYLOAD: &str = r#"{"format":1,"id":"notes","revision":1,"rules":[{"bundle_id":"com.example.notes","from":"1","below":"3","role":"AXButton","id":"bold","effects":["local_ui"]}]}"#;

    fn signed(signer: &Ed25519Signer, payload: &str) -> SignedPack {
        let id = key_id(&signer.public_key()).to_string();
        let signature = signer
            .sign(&SignedPack::message(&id, payload))
            .expect("signature");
        SignedPack {
            signature: signature.iter().map(|byte| format!("{byte:02x}")).collect(),
            payload: payload.into(),
            key_id: id,
        }
    }

    fn knows_bold(packs: &GuardrailPacks) -> bool {
        packs.effect_of(&ElementKey {
            bundle_id: "com.example.notes",
            version: "2.1",
            role: "AXButton",
            id: Some("bold"),
        }) != ActionEffect::UnknownEffect
    }

    #[test]
    fn only_tables_of_the_publisher_are_used() {
        let folder = tempfile::tempdir().expect("folder");
        let (ours, other) = (
            Ed25519Signer::from_seed(&[1; 32]),
            Ed25519Signer::from_seed(&[2; 32]),
        );
        let publisher = Some(Publisher(ours.public_key()));
        let write = |pack: &SignedPack| {
            let text = serde_json::to_vec(pack).expect("json");
            std::fs::write(folder.path().join("notes.json"), text).expect("file");
        };
        assert!(!knows_bold(&installed(folder.path(), publisher)));
        write(&signed(&other, PAYLOAD));
        assert!(!knows_bold(&installed(folder.path(), publisher)));
        let mut altered = signed(&ours, PAYLOAD);
        altered.payload = altered.payload.replace("local_ui", "send");
        write(&altered);
        assert!(!knows_bold(&installed(folder.path(), publisher)));
        write(&signed(&ours, PAYLOAD));
        assert!(knows_bold(&installed(folder.path(), publisher)));
        assert!(!knows_bold(&installed(folder.path(), None)));
    }
}
