//! Signed bundles: one file that holds a pack (`.latticepack`) or a skill (`.latticeskill`).
//!
//! ```text
//! LATBNDL1 | u32 | statement | u32 | envelope | contents of all files, in the statement's order
//! ```
//!
//! The statement is JSON: what this is, and the size and checksum of every file. Signatures and
//! the log proof in the envelope cover the statement, so they are checked before a single file is
//! written, and each file is checked while it is written. Lengths are big-endian.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{File, OpenOptions};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::checksum::{copy_exactly, damaged, unsuitable, BundleError, BundleResult, Checksum};
use crate::manifest::{is_pack_id, is_version, Manifest, PackKind, MAX_MANIFEST_BYTES};
use crate::signature::{is_valid, key_id, KeyRing, Signer};
use crate::transparency::{leaf, Checkpoint, LogProof};
use crate::types::Bytes;

const MAGIC: &[u8; 8] = b"LATBNDL1";
const FORMAT: &str = "lattice.bundle.v1";
const CONTEXT: &[u8] = b"lattice.bundle.v1\0";
const MAX_HEAD: usize = 1024 * 1024;
const MAX_FILES: usize = 4_096;
const MAX_TOTAL: u64 = 2 * 1024 * 1024 * 1024;
const MAX_PATH: usize = 240;
const MAX_SIGNATURES: usize = 8;

/// File that describes a pack.
pub const PACK_FILE: &str = "pack.json";
/// File that describes a skill.
pub const SKILL_FILE: &str = "SKILL.md";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BundleKind {
    Pack,
    Skill,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileEntry {
    /// Relative, with `/` between parts.
    pub path: String,
    pub size: u64,
    pub sha256: Checksum,
    pub executable: bool,
}

/// What is signed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Statement {
    format: String,
    pub kind: BundleKind,
    pub id: String,
    pub version: String,
    pub files: Vec<FileEntry>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct KeySignature {
    key_id: Checksum,
    signature: Bytes,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Envelope {
    signatures: Vec<KeySignature>,
    log: Option<LogProof>,
}

/// The part of a bundle before its files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    statement: Statement,
    statement_bytes: Vec<u8>,
    envelope: Envelope,
}

/// Ids of skills may also contain `_`, as existing skills do.
pub fn is_skill_id(id: &str) -> bool {
    is_pack_id(&id.replace('_', "-"))
}

/// A path that names the same file on every system and stays in its folder.
pub fn is_safe_path(path: &str) -> bool {
    path.len() <= MAX_PATH
        && path.is_ascii()
        && path.split('/').all(crate::wire::is_plain_file_name)
}

impl Statement {
    pub fn file(&self, path: &str) -> Option<&FileEntry> {
        self.files.iter().find(|file| file.path == path)
    }

    fn check(&self) -> BundleResult {
        let (id, describes) = match self.kind {
            BundleKind::Pack => (is_pack_id(&self.id), PACK_FILE),
            BundleKind::Skill => (is_skill_id(&self.id), SKILL_FILE),
        };
        if self.format != FORMAT || !id || !is_version(&self.version) {
            return damaged("the statement has an impossible name, version or format");
        }
        if self.files.len() > MAX_FILES || self.file(describes).is_none() {
            return damaged(format!("no `{describes}`, or too many files"));
        }
        let mut names = BTreeSet::new();
        let mut folders = BTreeSet::new();
        let mut total = 0_u64;
        for file in &self.files {
            total = total.saturating_add(file.size);
            let name = file.path.to_ascii_lowercase();
            for (at, _) in name.match_indices('/') {
                folders.insert(name[..at].to_owned());
            }
            if !is_safe_path(&file.path) || !names.insert(name) {
                return damaged(format!("impossible path `{}`", file.path.escape_debug()));
            }
        }
        if !names.is_disjoint(&folders) || total > MAX_TOTAL {
            return damaged("a file is also a folder, or the files are too large");
        }
        Ok(())
    }
}

/// Reads JSON that has exactly one way to be written, so no byte can change unnoticed.
fn exact<T: Serialize + for<'de> Deserialize<'de>>(bytes: &[u8]) -> BundleResult<T> {
    let value: T =
        serde_json::from_slice(bytes).map_err(|error| BundleError::Damaged(error.to_string()))?;
    match serde_json::to_vec(&value) {
        Ok(again) if again == bytes => Ok(value),
        _ => damaged("the head is not in its normal form"),
    }
}

fn json<T: Serialize>(value: &T) -> BundleResult<Vec<u8>> {
    let bytes =
        serde_json::to_vec(value).map_err(|error| BundleError::Unsuitable(error.to_string()))?;
    if bytes.len() > MAX_HEAD {
        return unsuitable("the head is too large");
    }
    Ok(bytes)
}

fn read_part(reader: &mut impl Read) -> BundleResult<Vec<u8>> {
    let mut length = [0; 4];
    reader.read_exact(&mut length)?;
    let length = u32::from_be_bytes(length) as usize;
    if length > MAX_HEAD {
        return damaged("the head is too large");
    }
    let mut bytes = vec![0; length];
    reader.read_exact(&mut bytes)?;
    Ok(bytes)
}

impl Head {
    fn read(reader: &mut impl Read) -> BundleResult<Self> {
        let mut magic = [0; 8];
        reader.read_exact(&mut magic)?;
        if &magic != MAGIC {
            return damaged("this is not a bundle");
        }
        let statement_bytes = read_part(reader)?;
        let statement: Statement = exact(&statement_bytes)?;
        statement.check()?;
        let envelope = exact(&read_part(reader)?)?;
        Ok(Self {
            statement,
            statement_bytes,
            envelope,
        })
    }

    /// Reads a head that was kept after an installation.
    pub fn parse(mut bytes: &[u8]) -> BundleResult<Self> {
        let head = Self::read(&mut bytes)?;
        if !bytes.is_empty() {
            return damaged("the head is followed by something else");
        }
        Ok(head)
    }

    pub fn to_bytes(&self) -> BundleResult<Vec<u8>> {
        let envelope = json(&self.envelope)?;
        let mut bytes = MAGIC.to_vec();
        for part in [&self.statement_bytes, &envelope] {
            let length = u32::try_from(part.len())
                .map_err(|error| BundleError::Unsuitable(error.to_string()))?;
            bytes.extend_from_slice(&length.to_be_bytes());
            bytes.extend_from_slice(part);
        }
        Ok(bytes)
    }

    pub fn statement(&self) -> &Statement {
        &self.statement
    }

    /// Name of the bundle: the checksum of what is signed.
    pub fn digest(&self) -> Checksum {
        Checksum::of(&self.statement_bytes)
    }

    /// Checkpoint of the log that proves the signature, to compare with others.
    pub fn checkpoint(&self) -> Option<&Checkpoint> {
        self.envelope.log.as_ref().map(|proof| &proof.checkpoint)
    }

    /// Finds the trusted publisher of this bundle.
    ///
    /// Signatures of unknown keys are skipped, but a wrong signature of a known key refuses the
    /// whole bundle.
    pub fn verify(&self, keys: &dyn KeyRing) -> BundleResult<String> {
        let digest = self.digest();
        if keys.is_revoked_bundle(&digest) {
            return Err(BundleError::Revoked("this version was taken back".into()));
        }
        if self.envelope.signatures.len() > MAX_SIGNATURES {
            return damaged("too many signatures");
        }
        let message = [CONTEXT, &self.statement_bytes].concat();
        let mut revoked = false;
        let mut vouching = Vec::new();
        for signature in &self.envelope.signatures {
            let Some(key) = keys.find(&signature.key_id) else {
                continue;
            };
            if key_id(&key.public_key) != signature.key_id
                || !is_valid(&key.public_key, &message, &signature.signature.0)
            {
                return damaged(format!("the signature of {} is wrong", key.publisher));
            }
            revoked |= key.revoked;
            if !key.revoked && key.kinds.contains(&self.statement.kind) {
                vouching.push((key, signature.key_id));
            }
        }
        let logged = match &self.envelope.log {
            None => None,
            Some(proof) => vouching
                .iter()
                .map(|(_, id)| proof.verify(&leaf(&digest, id), keys).map(|()| *id))
                .reduce(|one, other| one.or(other))
                .transpose()?,
        };
        vouching
            .into_iter()
            .find(|(key, id)| !key.needs_log || logged == Some(*id))
            .map(|(key, _)| key.publisher)
            .ok_or_else(|| {
                if revoked {
                    BundleError::Revoked("the key that signed it is no longer trusted".into())
                } else {
                    BundleError::Untrusted("no trusted key signed it as required".into())
                }
            })
    }
}

/// A bundle whose head is signed by someone the owner trusts. Only this can be unpacked.
pub struct VerifiedBundle<R> {
    head: Head,
    publisher: String,
    files: R,
}

impl VerifiedBundle<BufReader<File>> {
    pub fn open(path: &Path, keys: &dyn KeyRing) -> BundleResult<Self> {
        Self::read(BufReader::new(File::open(path)?), keys)
    }
}

impl<R: Read> VerifiedBundle<R> {
    pub fn read(mut reader: R, keys: &dyn KeyRing) -> BundleResult<Self> {
        let head = Head::read(&mut reader)?;
        let publisher = head.verify(keys)?;
        Ok(Self {
            head,
            publisher,
            files: reader,
        })
    }

    pub fn head(&self) -> &Head {
        &self.head
    }

    pub fn publisher(&self) -> &str {
        &self.publisher
    }

    /// Writes all files into a new folder. After an error the folder is incomplete and must go.
    pub fn extract(mut self, folder: &Path) -> BundleResult<Head> {
        std::fs::create_dir(folder)?;
        for file in &self.head.statement.files {
            let target = join(folder, &file.path);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut options = OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            std::os::unix::fs::OpenOptionsExt::mode(
                &mut options,
                if file.executable { 0o700 } else { 0o600 },
            );
            let mut writer = options.open(&target)?;
            let sum = copy_exactly(&mut self.files, &mut writer, file.size)?;
            if sum != file.sha256 {
                return damaged(format!("`{}` was changed", file.path));
            }
            writer.sync_all()?;
        }
        if self.files.read(&mut [0])? != 0 {
            return damaged("something follows the last file");
        }
        check_files(folder, &self.head)?;
        Ok(self.head)
    }
}

impl<R: Read + Seek> VerifiedBundle<R> {
    /// Reads and checks `pack.json` without unpacking the bundle, to show what a pack asks for.
    pub fn manifest(&mut self) -> BundleResult<Manifest> {
        let statement = &self.head.statement;
        let mut before = 0_u64;
        for file in &statement.files {
            if file.path != PACK_FILE {
                before = before.saturating_add(file.size);
                continue;
            }
            if file.size > MAX_MANIFEST_BYTES as u64 {
                return damaged("pack.json is too large");
            }
            let start = self.files.stream_position()?;
            self.files
                .seek(SeekFrom::Start(start.saturating_add(before)))?;
            let mut bytes = Vec::new();
            let sum = copy_exactly(&mut self.files, &mut bytes, file.size)?;
            self.files.seek(SeekFrom::Start(start))?;
            if sum != file.sha256 {
                return damaged("`pack.json` was changed");
            }
            let manifest = parse_manifest(&bytes)?;
            if manifest.id != statement.id || manifest.version != statement.version {
                return damaged("pack.json names another pack");
            }
            return Ok(manifest);
        }
        damaged("the bundle has no pack.json")
    }
}

pub(crate) fn join(folder: &Path, path: &str) -> PathBuf {
    path.split('/')
        .fold(folder.to_owned(), |all, part| all.join(part))
}

/// Checks that the described pack is the one that was signed.
fn check_files(folder: &Path, head: &Head) -> BundleResult {
    let statement = &head.statement;
    if statement.kind == BundleKind::Skill {
        return Ok(());
    }
    let manifest = read_manifest(folder)?;
    if manifest.id != statement.id || manifest.version != statement.version {
        return damaged("pack.json names another pack");
    }
    if manifest.kind == PackKind::Wasm && statement.file(&manifest.entry("")).is_none() {
        return damaged("the pack has no program");
    }
    Ok(())
}

pub(crate) fn read_manifest(folder: &Path) -> BundleResult<Manifest> {
    parse_manifest(&std::fs::read(folder.join(PACK_FILE))?)
}

fn parse_manifest(bytes: &[u8]) -> BundleResult<Manifest> {
    Manifest::parse(bytes).map_err(|error| {
        BundleError::Damaged(format!("pack.json: {}: {}", error.path, error.message))
    })
}

/// Compares an unpacked folder with its head: every file, and nothing else.
pub fn verify_folder(folder: &Path, head: &Head) -> BundleResult {
    let mut expected: BTreeMap<&str, &FileEntry> = head
        .statement
        .files
        .iter()
        .map(|file| (file.path.as_str(), file))
        .collect();
    for (path, source) in walk(folder)? {
        let Some(entry) = expected.remove(path.as_str()) else {
            return damaged(format!("`{path}` does not belong there"));
        };
        let mut file = File::open(&source)?;
        if file.metadata()?.len() != entry.size
            || copy_exactly(&mut file, &mut std::io::sink(), entry.size)? != entry.sha256
        {
            return damaged(format!("`{path}` was changed"));
        }
    }
    match expected.keys().next() {
        Some(missing) => damaged(format!("`{missing}` is missing")),
        None => Ok(()),
    }
}

/// All plain files below a folder, in order. Links and devices are refused.
fn walk(folder: &Path) -> BundleResult<BTreeMap<String, PathBuf>> {
    let mut files = BTreeMap::new();
    let mut open = vec![(String::new(), folder.to_owned())];
    while let Some((prefix, folder)) = open.pop() {
        for entry in std::fs::read_dir(folder)? {
            let entry = entry?;
            let name = entry.file_name();
            let path = format!("{prefix}{}", name.to_string_lossy());
            let kind = entry.file_type()?;
            if kind.is_dir() {
                open.push((format!("{path}/"), entry.path()));
            } else if kind.is_file() {
                files.insert(path, entry.path());
            } else {
                return unsuitable(format!("`{path}` is not a plain file"));
            }
            if files.len() > MAX_FILES {
                return unsuitable("too many files");
            }
        }
    }
    Ok(files)
}

/// A bundle in the making.
pub struct Draft {
    statement: Statement,
    statement_bytes: Vec<u8>,
    sources: Vec<PathBuf>,
}

impl Draft {
    /// Describes a folder with a `pack.json`, for example what `cargo pack build` wrote.
    pub fn pack(folder: &Path) -> BundleResult<Self> {
        let manifest = read_manifest(folder)?;
        Self::new(folder, BundleKind::Pack, &manifest.id, &manifest.version)
    }

    /// Describes a folder with a `SKILL.md`.
    pub fn skill(folder: &Path, id: &str, version: &str) -> BundleResult<Self> {
        Self::new(folder, BundleKind::Skill, id, version)
    }

    fn new(folder: &Path, kind: BundleKind, id: &str, version: &str) -> BundleResult<Self> {
        let mut files = Vec::new();
        let mut sources = Vec::new();
        for (path, source) in walk(folder)? {
            let mut file = File::open(&source)?;
            let size = file.metadata()?.len();
            files.push(FileEntry {
                size,
                sha256: copy_exactly(&mut file, &mut std::io::sink(), size)?,
                executable: kind == BundleKind::Pack && path.starts_with("bin/"),
                path,
            });
            sources.push(source);
        }
        let statement = Statement {
            format: FORMAT.into(),
            kind,
            id: id.into(),
            version: version.into(),
            files,
        };
        statement.check()?;
        Ok(Self {
            statement_bytes: json(&statement)?,
            statement,
            sources,
        })
    }

    pub fn digest(&self) -> Checksum {
        Checksum::of(&self.statement_bytes)
    }

    /// Entry for a transparency log once this signer signs.
    pub fn log_entry(&self, signer: &dyn Signer) -> Checksum {
        leaf(&self.digest(), &key_id(&signer.public_key()))
    }

    /// Signs and writes the bundle.
    pub fn write(
        self,
        signers: &[&dyn Signer],
        log: Option<LogProof>,
        out: impl Write,
    ) -> BundleResult<Head> {
        let message = [CONTEXT, &self.statement_bytes].concat();
        let signatures = signers
            .iter()
            .map(|signer| {
                Ok(KeySignature {
                    key_id: key_id(&signer.public_key()),
                    signature: Bytes(signer.sign(&message)?.to_vec()),
                })
            })
            .collect::<BundleResult<_>>()?;
        let head = Head {
            statement: self.statement,
            statement_bytes: self.statement_bytes,
            envelope: Envelope { signatures, log },
        };
        let mut out = BufWriter::new(out);
        out.write_all(&head.to_bytes()?)?;
        for (entry, source) in head.statement.files.iter().zip(&self.sources) {
            let mut file = File::open(source)?;
            if copy_exactly(&mut file, &mut out, entry.size)? != entry.sha256 {
                return unsuitable(format!("`{}` changed meanwhile", entry.path));
            }
        }
        out.flush()?;
        Ok(head)
    }
}
