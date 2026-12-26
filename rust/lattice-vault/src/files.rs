//! Files with personal content that are not databases.
//!
//! [`read`] and [`write`] take the place of their namesakes in `std::fs` for the paths that
//! [`holds_content`] names. Files are written sealed once their data folder is protected, and
//! both forms are read, so a folder may hold a mix while it is being converted.

use std::borrow::Cow;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use base64::engine::general_purpose::STANDARD as BASE64;
use base64::Engine as _;

use crate::keyfile;
use crate::registry::{self, Protection};
use crate::{sealed, Key, Vault, VaultError};

const CONTEXT: &[u8] = b"lattice.file.v1";
const LINE_CONTEXT: &[u8] = b"lattice.line.v1";
const LINE: &str = "LATLINE1:";

/// Files at the top of a data folder. Copies such as `workspace_os.json.bak` count as well.
const FILES: &[&str] = &[
    "agent_registry.json",
    "appearance.json",
    "audit_log.json",
    "brain_peers.json",
    "chat_document_sessions.json",
    "chat_history.json",
    "custom_mcps.json",
    "device_identity.key",
    "device_sync.json",
    "device_sync.key",
    "erasures.json",
    "folder_watch.json",
    "folder_watch_state.json",
    "funnel_metrics.json",
    "hooks.json",
    "hooks_runs.json",
    "hybrid_policy.json",
    "indexed_folders.json",
    "invitations.json",
    "network_boundary.json",
    "observation.json",
    "org_governance_policies.json",
    "permission_mode.json",
    "permission_queue.json",
    "screen_macros.json",
    "sessions.json",
    "sso_config.json",
    "users.json",
    "vpc_config.json",
    "workspace_os.json",
];

/// Folders whose files all hold content.
const FOLDERS: &[&str] = &[
    "ann",
    "device_files",
    "knowledge_graph_blobs",
    "project_sessions",
    "rust_agent_runs",
    "snapshots",
    "spatial_exports",
    "trajectories",
    "workspace_snapshots",
];

/// Where exports go. Only the backups that the app makes there are sealed, since the owner asks
/// for the other files to use them elsewhere.
const EXPORTS: &str = "workspace_exports";

fn is_backup(name: &str) -> bool {
    ["kg-backup-", "kg-pre-restore-"]
        .iter()
        .any(|kind| name.starts_with(kind))
}

/// Whether `name` is one of the names, or a copy that was put beside it.
fn is_named(names: &[&str], name: &str) -> bool {
    names.iter().any(|known| {
        name.strip_prefix(known)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
    })
}

/// Whether the file at `relative`, counted from the data folder, holds personal content.
pub fn holds_content(relative: &Path) -> bool {
    let mut parts = relative.iter().filter_map(|part| part.to_str());
    let Some(first) = parts.next() else {
        return false;
    };
    if let Some(second) = parts.next() {
        return is_named(FOLDERS, first)
            || (first == EXPORTS && parts.next().is_none() && is_backup(second));
    }
    is_named(FILES, first)
}

fn locked(root: &Path) -> io::Error {
    VaultError::Locked(root.display().to_string()).into()
}

/// The keys that new content at `path` must be sealed with, if it must be sealed at all.
fn keys_for(path: &Path) -> io::Result<Option<Arc<Vault>>> {
    let inside = |root: &Path| {
        registry::relative_to(root, path).is_some_and(|relative| holds_content(&relative))
    };
    match registry::protection_of(path) {
        Protection::Open(vault) if inside(vault.root()) => Ok(Some(vault)),
        Protection::Locked(root) if inside(&root) => Err(locked(&root)),
        _ => Ok(None),
    }
}

/// The bytes to store at `path`: sealed where the folder is protected, unchanged elsewhere.
pub fn to_store<'a>(path: &Path, plain: &'a [u8]) -> io::Result<Cow<'a, [u8]>> {
    match keys_for(path)? {
        Some(vault) => Ok(Cow::Owned(sealed::seal(&vault.file_key(), CONTEXT, plain)?)),
        None => Ok(Cow::Borrowed(plain)),
    }
}

/// The lines to append to the file at `path`. Each line is sealed on its own.
pub fn lines_to_store<'a>(path: &Path, lines: &'a str) -> io::Result<Cow<'a, str>> {
    let Some(vault) = keys_for(path)? else {
        return Ok(Cow::Borrowed(lines));
    };
    let key = vault.file_key();
    let mut stored = String::new();
    for line in lines.lines() {
        stored.push_str(LINE);
        stored.push_str(&BASE64.encode(sealed::seal(&key, LINE_CONTEXT, line.as_bytes())?));
        stored.push('\n');
    }
    Ok(Cow::Owned(stored))
}

fn key_for(path: &Path, id: crate::secret::KeyId) -> io::Result<Key> {
    registry::key_named(path, id).ok_or_else(|| match registry::protection_of(path) {
        Protection::Locked(root) => locked(&root),
        _ => VaultError::WrongKey.into(),
    })
}

fn unseal(path: &Path, context: &[u8], stored: &[u8]) -> io::Result<Vec<u8>> {
    let mut rest = stored;
    let header = sealed::Header::read(&mut rest)?
        .ok_or_else(|| VaultError::Damaged("the seal has no header".into()))?;
    let key = key_for(path, header.key_id())?;
    sealed::open(&key, context, stored).map_err(Into::into)
}

/// The content of bytes that were read from `path`, whichever form they have.
pub fn from_store(path: &Path, stored: Vec<u8>) -> io::Result<Vec<u8>> {
    if sealed::is_sealed(&stored) {
        return unseal(path, CONTEXT, &stored);
    }
    let marked = |line: &[u8]| line.starts_with(LINE.as_bytes());
    let by_line = path.extension().is_some_and(|kind| kind == "jsonl");
    if !by_line || !stored.split(|byte| *byte == b'\n').any(marked) {
        return Ok(stored);
    }
    let mut plain = Vec::with_capacity(stored.len());
    for line in stored.split_inclusive(|byte| *byte == b'\n') {
        if !marked(line) {
            plain.extend_from_slice(line);
            continue;
        }
        // WHY: a line without its end was cut off by a crash and was never acknowledged.
        let Some(text) = line.strip_suffix(b"\n") else {
            continue;
        };
        let bytes = BASE64
            .decode(&text[LINE.len()..])
            .map_err(|_| VaultError::Damaged("a line does not match its seal".into()))?;
        plain.extend(unseal(path, LINE_CONTEXT, &bytes)?);
        plain.push(b'\n');
    }
    Ok(plain)
}

/// Reads a whole file in either form.
pub fn read(path: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    let path = path.as_ref();
    from_store(path, std::fs::read(path)?)
}

/// Reads a whole text file in either form.
pub fn read_to_string(path: impl AsRef<Path>) -> io::Result<String> {
    String::from_utf8(read(path)?)
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error.utf8_error()))
}

/// Writes a whole file, sealed where its folder is protected.
pub fn write(path: impl AsRef<Path>, plain: impl AsRef<[u8]>) -> io::Result<()> {
    let path = path.as_ref();
    std::fs::write(path, to_store(path, plain.as_ref())?)
}

/// Replaces a file in one step with bytes that [`to_store`] made.
pub fn replace(path: &Path, stored: &[u8]) -> io::Result<()> {
    sealed::replace(path, stored).map_err(Into::into)
}

/// An open file in either form.
pub enum Reader {
    Plain(std::fs::File),
    Sealed(Box<sealed::SealedFile<std::fs::File>>),
    Lines(io::Cursor<Vec<u8>>),
}

impl Reader {
    /// How many bytes the content has.
    pub fn size(&self) -> io::Result<u64> {
        match self {
            Self::Plain(file) => Ok(file.metadata()?.len()),
            Self::Sealed(file) => Ok(file.size()),
            Self::Lines(lines) => Ok(lines.get_ref().len() as u64),
        }
    }
}

impl Read for Reader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(file) => file.read(out),
            Self::Sealed(file) => file.read(out),
            Self::Lines(lines) => lines.read(out),
        }
    }
}

impl Seek for Reader {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        match self {
            Self::Plain(file) => file.seek(to),
            Self::Sealed(file) => file.seek(to),
            Self::Lines(lines) => lines.seek(to),
        }
    }
}

/// Opens a file in either form for reading. Only the parts that are asked for are read.
pub fn open(path: impl AsRef<Path>) -> io::Result<Reader> {
    let path = path.as_ref();
    let mut file = std::fs::File::open(path)?;
    if let Some(header) = sealed::Header::read(&mut file)? {
        let key = key_for(path, header.key_id())?;
        let file = sealed::SealedFile::new(file, &header, &key, CONTEXT)?;
        return Ok(Reader::Sealed(Box::new(file)));
    }
    file.rewind()?;
    if path.extension().is_some_and(|kind| kind == "jsonl") {
        return Ok(Reader::Lines(io::Cursor::new(read(path)?)));
    }
    Ok(Reader::Plain(file))
}

/// Takes content piece by piece. Nothing is complete until [`Writer::finish`] returns.
pub enum Writer<W: Write> {
    Plain(W),
    Sealed(Box<sealed::SealedWriter<W>>),
}

impl<W: Write> Writer<W> {
    /// Writes to `inner` what belongs at `path`, sealed where its folder is protected.
    pub fn new(path: &Path, inner: W) -> io::Result<Self> {
        Ok(match keys_for(path)? {
            Some(vault) => {
                let sealed = sealed::SealedWriter::new(inner, &vault.file_key(), CONTEXT)?;
                Self::Sealed(Box::new(sealed))
            }
            None => Self::Plain(inner),
        })
    }

    pub fn finish(self) -> io::Result<W> {
        match self {
            Self::Plain(mut inner) => inner.flush().map(|()| inner),
            Self::Sealed(sealed) => sealed.finish(),
        }
    }
}

impl<W: Write> Write for Writer<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(inner) => inner.write(bytes),
            Self::Sealed(sealed) => sealed.write(bytes),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(inner) => inner.flush(),
            Self::Sealed(sealed) => sealed.flush(),
        }
    }
}

fn collect(folder: &Path, found: &mut Vec<PathBuf>) -> io::Result<()> {
    let entries = match std::fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    };
    for entry in entries {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            collect(&entry.path(), found)?;
        } else if kind.is_file() {
            found.push(entry.path());
        }
    }
    Ok(())
}

/// Every file with personal content in a data folder, databases left out.
pub fn content_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        let name = PathBuf::from(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_file() && holds_content(&name) {
            found.push(entry.path());
        } else if kind.is_dir() && name.to_str().is_some_and(|name| is_named(FOLDERS, name)) {
            collect(&entry.path(), &mut found)?;
        }
    }
    let mut exports = Vec::new();
    collect(&root.join(EXPORTS), &mut exports)?;
    found.extend(
        exports
            .into_iter()
            .filter(|path| path.strip_prefix(root).is_ok_and(holds_content)),
    );
    found.sort();
    Ok(found)
}

fn first_bytes(path: &Path) -> io::Result<Vec<u8>> {
    let mut start = Vec::new();
    std::fs::File::open(path)?
        .take(64)
        .read_to_end(&mut start)?;
    Ok(start)
}

/// Files that anyone who can open the data folder can read.
pub fn plain_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    let mut plain = Vec::new();
    for path in content_files(root)? {
        let start = first_bytes(&path)?;
        if !start.is_empty() && !sealed::is_sealed(&start) && !start.starts_with(LINE.as_bytes()) {
            plain.push(path);
        }
    }
    Ok(plain)
}

fn is_current(key: &Key, start: &[u8]) -> io::Result<bool> {
    let header = sealed::Header::read(&mut { start })?;
    Ok(header.is_some_and(|header| header.key_id() == key.id()))
}

fn lines_are_current(key: &Key, stored: &[u8]) -> bool {
    stored
        .split(|byte| *byte == b'\n')
        .filter(|line| !line.is_empty())
        .all(|line| {
            line.strip_prefix(LINE.as_bytes())
                .and_then(|text| BASE64.decode(text).ok())
                .is_some_and(|seal| is_current(key, &seal).unwrap_or(false))
        })
}

/// Whether `name` is that of a file or folder which has yet to be finished.
fn is_leftover(name: &str) -> bool {
    name.strip_prefix(".tmp").is_some_and(|rest| {
        rest.len() == 6 && rest.bytes().all(|byte| byte.is_ascii_alphanumeric())
    })
}

/// Removes what a crash left at the top of the data folder. Folders with content need no such
/// care, because every file in them is converted.
fn remove_leftovers(root: &Path) -> io::Result<()> {
    for entry in std::fs::read_dir(root)? {
        let entry = entry?;
        if !entry.file_name().to_str().is_some_and(is_leftover) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            std::fs::remove_dir_all(entry.path())?;
        } else if kind.is_file() {
            std::fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Brings every file with personal content into the form the vault asks for: sealed, or readable
/// again when protection is being removed. Each file is replaced in one step, so an interrupted
/// run is finished by the next one. Returns how many files changed.
pub fn convert_all(vault: &Vault) -> io::Result<usize> {
    let remove = vault.intent() == keyfile::Intent::Remove;
    let key = vault.file_key();
    let mut changed = 0;
    remove_leftovers(vault.root())?;
    for path in content_files(vault.root())? {
        let start = first_bytes(&path)?;
        if start.is_empty() || (!remove && is_current(&key, &start)?) {
            continue;
        }
        let stored = std::fs::read(&path)?;
        if !remove && lines_are_current(&key, &stored) {
            continue;
        }
        let plain = from_store(&path, stored.clone())?;
        let wanted = if remove {
            plain
        } else if path.extension().is_some_and(|kind| kind == "jsonl") {
            match String::from_utf8(plain) {
                Ok(text) => lines_to_store(&path, &text)?.into_owned().into_bytes(),
                Err(error) => sealed::seal(&key, CONTEXT, error.as_bytes())?,
            }
        } else {
            sealed::seal(&key, CONTEXT, &plain)?
        };
        if wanted == stored {
            continue;
        }
        let permissions = std::fs::metadata(&path)?.permissions();
        sealed::replace(&path, &wanted)?;
        std::fs::set_permissions(&path, permissions)?;
        changed += 1;
    }
    Ok(changed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Intent;

    const SECRET: &[u8] = b"the quarterly figures of the north region";

    fn holds(path: &Path, text: &[u8]) -> bool {
        std::fs::read(path)
            .unwrap()
            .windows(text.len())
            .any(|window| window == text)
    }

    fn seed(root: &Path) -> Vec<PathBuf> {
        let files = [
            "workspace_os.json",
            "workspace_os.json.bak",
            "knowledge_graph_blobs/ab/report.bin",
            "ann/one.index",
            "trajectories/run.jsonl",
            "workspace_exports/kg-pre-restore-1.zip",
        ];
        files
            .iter()
            .map(|name| {
                let path = root.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, [SECRET, b"\n"].concat()).unwrap();
                path
            })
            .collect()
    }

    #[test]
    fn files_move_to_the_sealed_form_and_back() {
        let dir = tempfile::tempdir().unwrap();
        let files = seed(dir.path());
        let other = dir.path().join("engines.json");
        std::fs::write(&other, b"{}").unwrap();
        assert_eq!(plain_files(dir.path()).unwrap().len(), files.len());
        std::env::set_var(crate::device::KEYSTORE_ENV, "software");
        let vault = Arc::new(Vault::create(dir.path(), "now").unwrap().vault);
        assert!(read(&files[0]).is_ok(), "a plain file stays readable");
        assert!(
            write(&files[0], b"new").is_err(),
            "nothing goes in while locked"
        );
        registry::publish(&vault);
        let unfinished = [".tmpAb12Cd", ".tmpfolder/snapshot.sqlite", ".tmp-mine"];
        std::fs::create_dir(dir.path().join(".tmpfolder")).unwrap();
        for name in unfinished {
            std::fs::write(dir.path().join(name), SECRET).unwrap();
        }

        assert_eq!(convert_all(&vault).unwrap(), files.len());
        assert_eq!(
            unfinished.map(|name| dir.path().join(name).exists()),
            [false, false, true]
        );
        assert_eq!(
            convert_all(&vault).unwrap(),
            0,
            "a second run has nothing to do"
        );
        assert!(plain_files(dir.path()).unwrap().is_empty());
        assert_eq!(std::fs::read(&other).unwrap(), b"{}");
        for path in &files {
            assert!(!holds(path, b"quarterly"), "{}", path.display());
            assert_eq!(read(path).unwrap(), [SECRET, b"\n"].concat());
        }
        let blob = &files[2];
        write(blob, b"something else entirely").unwrap();
        assert!(!holds(blob, b"entirely"));

        let before = std::fs::read(blob).unwrap();
        vault.begin_key_change().unwrap();
        assert_eq!(read(blob).unwrap(), b"something else entirely");
        convert_all(&vault).unwrap();
        vault.finish_key_change().unwrap();
        assert_eq!(read(blob).unwrap(), b"something else entirely");
        std::fs::write(blob, before).unwrap();
        assert!(read(blob).is_err(), "the earlier key is gone");
        write(blob, b"something else entirely").unwrap();

        vault.set_intent(Intent::Remove).unwrap();
        convert_all(&vault).unwrap();
        assert_eq!(std::fs::read(blob).unwrap(), b"something else entirely");
        assert!(holds(&files[4], b"quarterly"));
        registry::withdraw(dir.path());
    }

    #[test]
    fn a_sealed_file_is_not_read_as_text_while_locked() {
        let dir = tempfile::tempdir().unwrap();
        let path = seed(dir.path()).remove(0);
        std::env::set_var(crate::device::KEYSTORE_ENV, "software");
        let vault = Arc::new(Vault::create(dir.path(), "now").unwrap().vault);
        registry::publish(&vault);
        convert_all(&vault).unwrap();
        registry::withdraw(dir.path());
        let error = read(&path).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn lines_are_sealed_one_by_one_and_a_torn_end_is_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trajectories/run.jsonl");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "old\n").unwrap();
        std::env::set_var(crate::device::KEYSTORE_ENV, "software");
        let vault = Arc::new(Vault::create(dir.path(), "now").unwrap().vault);
        registry::publish(&vault);
        let more = lines_to_store(&path, "first\nsecond\n").unwrap();
        let whole = format!("old\n{more}");
        std::fs::write(&path, &whole).unwrap();
        assert_eq!(read_to_string(&path).unwrap(), "old\nfirst\nsecond\n");
        std::fs::write(&path, &whole[..whole.len() - 9]).unwrap();
        assert_eq!(read_to_string(&path).unwrap(), "old\nfirst\n");
        registry::withdraw(dir.path());
    }

    #[test]
    fn only_content_counts_as_content() {
        for name in [
            "users.json",
            "users.json.old",
            "ann/a.v2",
            "snapshots/x/y.blob",
        ] {
            assert!(holds_content(Path::new(name)), "{name}");
        }
        for name in [
            "",
            "users.jsonx",
            "cloud_provider.json",
            "models/onnx/a",
            "vault/keys.json",
        ] {
            assert!(!holds_content(Path::new(name)), "{name}");
        }
    }
}
