use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::time::Duration;

use lattice_backends::runtime::offline as models;
use lattice_egress::Method;
use lattice_host::gateway::offline_bundle::admit;
use lattice_plugin_api::checksum::{copy_exactly, Checksum};
use lattice_plugin_api::offline::{
    Anchor, Catalog, Entry, PublishedLog, Purpose, SignedCatalog, CATALOG_FILE, FILES_FOLDER,
    FORMAT, LOG_FILE,
};
use serde::Deserialize;
use serde_json::{json, Value};

use super::org::{public_key, read_json, Secret};
use super::{body, failure, print_json, usage, Args, Gateway, Result};

pub const USAGE: &str = "bundle [status|create <contents.json> <new folder> --key <key file>|verify <folder> --public-key <file>|install <folder> [--public-key <file>]]";

/// What somebody wants in a bundle.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Contents {
    name: String,
    #[serde(default)]
    models: Vec<Model>,
    #[serde(default)]
    packs: Vec<PathBuf>,
    #[serde(default)]
    data: Vec<Data>,
    #[serde(default)]
    other: Vec<PathBuf>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Model {
    repo: String,
    revision: String,
    folder: PathBuf,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Data {
    path: PathBuf,
    to: String,
}

fn told<'a, E: std::fmt::Display>(path: &'a Path) -> impl Fn(E) -> super::Error + 'a {
    move |error| failure(format!("{}: {error}", path.display()))
}

fn take(from: &Path, files: &Path, purpose: Purpose) -> Result<Entry> {
    let source = std::fs::File::open(from).map_err(told(from))?;
    let bytes = source.metadata().map_err(told(from))?.len();
    let waiting = files.join("arriving");
    let mut target = std::fs::File::create(&waiting).map_err(told(&waiting))?;
    let sha256: Checksum =
        copy_exactly(&mut BufReader::new(source), &mut target, bytes).map_err(told(from))?;
    target.sync_all().map_err(told(&waiting))?;
    let place = files.join(sha256.to_string());
    std::fs::rename(&waiting, &place).map_err(told(&place))?;
    Ok(Entry {
        name: from
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        sha256,
        bytes,
        purpose,
    })
}

fn gather(contents: &Contents, files: &Path) -> Result<Vec<Entry>> {
    let mut entries = Vec::new();
    for model in &contents.models {
        let found = models::files_of(&model.folder);
        if found.is_empty() {
            return Err(failure(format!(
                "{}: no file of a model",
                model.folder.display()
            )));
        }
        for file in found {
            let purpose = Purpose::Model {
                repo: model.repo.clone(),
                revision: model.revision.clone(),
                file: file
                    .components()
                    .map(|part| part.as_os_str().to_string_lossy())
                    .collect::<Vec<_>>()
                    .join("/"),
            };
            entries.push(take(&model.folder.join(file), files, purpose)?);
        }
    }
    for pack in &contents.packs {
        entries.push(take(pack, files, Purpose::Pack)?);
    }
    for data in &contents.data {
        let purpose = Purpose::Data {
            to: data.to.clone(),
        };
        entries.push(take(&data.path, files, purpose)?);
    }
    for other in &contents.other {
        entries.push(take(other, files, Purpose::Other)?);
    }
    Ok(entries)
}

/// Writes beside the file first, so a stop in between leaves the old one whole.
fn replace(path: &Path, value: &impl serde::Serialize) -> Result {
    let text = serde_json::to_string(value).map_err(failure)?;
    lattice_auth::atomic::try_write_text(path, &text).map_err(told(path))
}

fn create(contents: &Path, folder: &Path, args: &Args) -> Result<Value> {
    let (secret, key_file) = Secret::read(args)?;
    let signer = secret.signer()?;
    let contents: Contents = read_json(contents)?;
    std::fs::create_dir(folder).map_err(told(folder))?;
    let files = folder.join(FILES_FOLDER);
    std::fs::create_dir(&files).map_err(told(&files))?;
    let entries = gather(&contents, &files)?;
    let catalog = Catalog {
        format: FORMAT,
        organization_id: secret.organization_id.clone(),
        name: contents.name,
        created_at: std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(failure)?
            .as_secs() as i64,
        entries,
    };
    let signed = SignedCatalog::sign(&catalog, &signer).map_err(failure)?;
    let kept = key_file.with_extension("log.json");
    let before = match kept.try_exists().map_err(told(&kept))? {
        true => Some(read_json(&kept)?),
        false => None,
    };
    let log = PublishedLog::publish(before, &secret.organization_id, &signed, &signer)
        .map_err(failure)?;
    replace(&kept, &log)?;
    replace(&folder.join(LOG_FILE), &log)?;
    replace(&folder.join(CATALOG_FILE), &signed)?;
    Ok(
        json!({"folder": folder, "name": catalog.name, "files": catalog.entries.len(),
        "bytes": catalog.entries.iter().map(|entry| entry.bytes).sum::<u64>(),
        "log": kept, "key": secret.public()?}),
    )
}

fn verify(folder: &Path, args: &Args) -> Result<Value> {
    let key = public_key(args)?
        .ok_or_else(|| usage("--public-key names the public key of the organization"))?;
    let admitted = admit(folder, Anchor::default(), None, Some(key)).map_err(failure)?;
    for entry in &admitted.catalog.entries {
        let path = entry.file_in(folder);
        let file = std::fs::File::open(&path).map_err(told(&path))?;
        let sum = copy_exactly(&mut BufReader::new(file), &mut std::io::sink(), entry.bytes)
            .map_err(told(&path))?;
        if sum != entry.sha256 {
            return Err(failure(format!(
                "{}: not the file that was signed",
                entry.name
            )));
        }
    }
    Ok(json!({"name": admitted.catalog.name,
        "organization_id": admitted.catalog.organization_id,
        "files": admitted.catalog.entries}))
}

async fn install(gateway: &Gateway, folder: &Path, args: &Args) -> Result<Value> {
    let folder = folder.canonicalize().map_err(told(folder))?;
    let mut offered = json!({ "path": folder });
    if let Some(key) = public_key(args)? {
        offered["key"] = json!(key);
    }
    let mut view = gateway
        .json(body(
            gateway.request(Method::POST, "/admin/offline-bundle"),
            &offered,
        ))
        .await?;
    while view["install"]["state"] == "running" {
        tokio::time::sleep(Duration::from_millis(500)).await;
        view = status(gateway).await?;
    }
    if view["install"]["state"] == "done" {
        Ok(view)
    } else {
        Err(failure(
            view["install"]["detail"]
                .as_str()
                .unwrap_or("the installation did not finish"),
        ))
    }
}

async fn status(gateway: &Gateway) -> Result<Value> {
    gateway
        .json(gateway.request(Method::GET, "/admin/offline-bundle"))
        .await
}

pub async fn run(gateway: &Gateway, args: &Args) -> Result {
    let words: Vec<_> = args.positionals.iter().map(String::as_str).collect();
    let value = match words.as_slice() {
        [] | ["status"] => status(gateway).await?,
        ["create", contents, folder] => create(Path::new(contents), Path::new(folder), args)?,
        ["verify", folder] => verify(Path::new(folder), args)?,
        ["install", folder] => install(gateway, Path::new(folder), args).await?,
        _ => return Err(usage("expected bundle status, create, verify or install")),
    };
    print_json(&value);
    Ok(())
}
