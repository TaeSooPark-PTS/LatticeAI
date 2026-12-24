//! Makes and checks signed bundles.
//!
//! ```text
//! bundle key    KEY_FILE                       make a key; print the public key and its id
//! bundle public KEY_FILE                       print the public key of a key
//! bundle pack   KEY_FILE FOLDER OUT            sign a folder that `cargo pack build` wrote
//! bundle skill  KEY_FILE FOLDER ID VERSION OUT sign a folder with a SKILL.md
//! bundle verify PUBLIC_KEY BUNDLE              check a bundle
//! ```
//!
//! A key file holds 32 random bytes and stays outside of every repository.

use std::fs::OpenOptions;
use std::io::{Read, Write};
use std::path::Path;

use lattice_plugin_api::bundle::{BundleKind, Draft, VerifiedBundle};
use lattice_plugin_api::checksum::Checksum;
use lattice_plugin_api::signature::{key_id, Ed25519Signer, Signer, StaticKeys, TrustedKey};

type Failed = Box<dyn std::error::Error>;

fn seed(path: &str) -> Result<Ed25519Signer, Failed> {
    let bytes: [u8; 32] = std::fs::read(path)?
        .as_slice()
        .try_into()
        .map_err(|_| "a key file has 32 bytes")?;
    Ok(Ed25519Signer::from_seed(&bytes))
}

fn new_key(path: &str) -> Result<(), Failed> {
    let mut bytes = [0; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)?.write_all(&bytes)?;
    Ok(())
}

fn write(draft: Draft, signer: &Ed25519Signer, out: &str) -> Result<(), Failed> {
    let file = OpenOptions::new().write(true).create_new(true).open(out)?;
    let head = draft.write(&[signer], None, file)?;
    println!("{} {out}", head.digest());
    Ok(())
}

fn main() -> Result<(), Failed> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let arguments: Vec<&str> = arguments.iter().map(String::as_str).collect();
    match arguments.as_slice() {
        ["key", path] => {
            new_key(path)?;
            let public = seed(path)?.public_key();
            println!(
                "public key {}\nkey id     {}",
                Checksum(public),
                key_id(&public)
            );
        }
        ["public", path] => println!("public key {}", Checksum(seed(path)?.public_key())),
        ["pack", key, folder, out] => write(Draft::pack(Path::new(folder))?, &seed(key)?, out)?,
        ["skill", key, folder, id, version, out] => {
            write(
                Draft::skill(Path::new(folder), id, version)?,
                &seed(key)?,
                out,
            )?;
        }
        ["verify", public, bundle] => {
            let key = TrustedKey {
                public_key: Checksum::parse(public).ok_or("not a public key")?.0,
                publisher: "this key".into(),
                kinds: vec![BundleKind::Pack, BundleKind::Skill],
                revoked: false,
                needs_log: false,
            };
            let keys = StaticKeys {
                keys: vec![key],
                ..StaticKeys::default()
            };
            let folder =
                std::env::temp_dir().join(format!("lattice-bundle-{}", std::process::id()));
            let result = VerifiedBundle::open(Path::new(bundle), &keys)?.extract(&folder);
            std::fs::remove_dir_all(&folder)?;
            let head = result?;
            let statement = head.statement();
            println!(
                "ok {} {} {}",
                statement.id,
                statement.version,
                head.digest()
            );
        }
        _ => return Err("see the top of examples/bundle.rs".into()),
    }
    Ok(())
}
