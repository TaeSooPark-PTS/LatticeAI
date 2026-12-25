use std::io::Write;
use std::path::{Path, PathBuf};

use lattice_auth::org::{OrgKey, OrgPolicy, SignedPolicy};
use lattice_egress::Method;
use lattice_plugin_api::signature::{Ed25519Signer, Signer};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{body, failure, print_json, usage, Args, Gateway, Result};

pub const USAGE: &str = "org [status|keygen <organization> <key file>|sign <policy.json> --key <key file>|install <signed.json> [--public-key <file>]]";

/// The secret of an organization, in a file that only its owner reads.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Secret {
    pub organization_id: String,
    seed: String,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Secret {
    pub fn read(args: &Args) -> Result<(Self, PathBuf)> {
        let path = PathBuf::from(
            args.get("--key")
                .ok_or_else(|| usage("--key names the key file of the organization"))?,
        );
        Ok((read_json(&path)?, path))
    }

    pub fn signer(&self) -> Result<Ed25519Signer> {
        let key = OrgKey {
            organization_id: self.organization_id.clone(),
            public_key: self.seed.clone(),
        };
        let seed = key
            .bytes()
            .ok_or_else(|| failure("the key file holds no key"))?;
        Ok(Ed25519Signer::from_seed(&seed))
    }

    pub fn public(&self) -> Result<OrgKey> {
        Ok(OrgKey {
            organization_id: self.organization_id.clone(),
            public_key: hex(&self.signer()?.public_key()),
        })
    }
}

pub fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T> {
    let told = |error: &dyn std::fmt::Display| failure(format!("{}: {error}", path.display()));
    let text = std::fs::read(path).map_err(|error| told(&error))?;
    serde_json::from_slice(&text).map_err(|error| told(&error))
}

pub fn public_key(args: &Args) -> Result<Option<OrgKey>> {
    args.get("--public-key")
        .map(|path| read_json(Path::new(path)))
        .transpose()
}

fn keygen(organization: &str, path: &Path) -> Result<Value> {
    if organization.trim().is_empty() {
        return Err(usage("the organization needs a name"));
    }
    let mut seed = [0_u8; 32];
    getrandom::fill(&mut seed).map_err(failure)?;
    let secret = Secret {
        organization_id: organization.to_owned(),
        seed: hex(&seed),
    };
    let public = secret.public()?;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let told = |error: std::io::Error| failure(format!("{}: {error}", path.display()));
    let mut file = options.open(path).map_err(told)?;
    file.write_all(serde_json::to_string(&secret).map_err(failure)?.as_bytes())
        .and_then(|()| file.sync_all())
        .map_err(told)?;
    serde_json::to_value(public).map_err(failure)
}

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let words: Vec<_> = args.positionals.iter().map(String::as_str).collect();
    let value = match words.as_slice() {
        [] | ["status"] => {
            gateway
                .json(gateway.request(Method::GET, "/admin/org-policy"))
                .await?
        }
        ["keygen", organization, path] => keygen(organization, Path::new(path))?,
        ["sign", path] => {
            let policy: OrgPolicy = read_json(Path::new(path))?;
            let (secret, _) = Secret::read(args)?;
            if policy.organization_id != secret.organization_id {
                return Err(failure("the policy belongs to another organization"));
            }
            let signed = SignedPolicy::sign(&policy, &secret.signer()?).map_err(failure)?;
            serde_json::to_value(signed).map_err(failure)?
        }
        ["install", path] => {
            let signed: SignedPolicy = read_json(Path::new(path))?;
            let mut offered = json!({"payload": signed.payload, "signature": signed.signature});
            if let Some(key) = public_key(args)? {
                offered["key"] = json!(key);
            }
            gateway
                .json(body(
                    gateway.request(Method::POST, "/admin/org-policy"),
                    &offered,
                ))
                .await?
        }
        _ => return Err(usage("expected org status, keygen, sign or install")),
    };
    print_json(&value);
    Ok(())
}
