//! Compiled components on disk.
//!
//! Running a compiled component means running its machine code, so only this process writes these
//! files, and each one carries a checksum made with the secret of this installation. A file that
//! does not match is thrown away and made again from the signed component.

use std::fs::{File, OpenOptions};
use std::hash::{Hash, Hasher};
use std::io::{Error, ErrorKind, Read, Result, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};
use wasmtime::component::Component;
use wasmtime::Engine;

/// Folders above this size lose the files that were made first.
const MAX_CACHE_BYTES: u64 = 512 * 1024 * 1024;

const MAX_COMPILED_BYTES: u64 = 512 * 1024 * 1024;
const TAG_BYTES: usize = 32;
const EXTENSION: &str = "cwasm";

#[derive(Debug, Clone)]
pub struct Cache {
    folder: PathBuf,
    key: [u8; 32],
    /// Names the engine version, the processor and every setting that changes the machine code.
    engine: String,
}

/// [`Hasher`] that keeps all of SHA-256, because sixty-four bits are too few for a file name that
/// decides which machine code runs.
struct WideHasher(Sha256);

impl Hasher for WideHasher {
    fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    fn finish(&self) -> u64 {
        let digest = self.0.clone().finalize();
        digest
            .iter()
            .take(8)
            .fold(0, |sum, byte| (sum << 8) | u64::from(*byte))
    }
}

pub fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write as _;
    bytes.iter().fold(String::new(), |mut text, byte| {
        write!(text, "{byte:02x}").unwrap_or_default();
        text
    })
}

/// Identity of an engine for [`Cache`].
pub fn engine_id(engine: &Engine) -> String {
    let mut hasher = WideHasher(Sha256::new());
    engine.precompile_compatibility_hash().hash(&mut hasher);
    hasher.write(std::env::consts::ARCH.as_bytes());
    hasher.write(std::env::consts::OS.as_bytes());
    hex(&hasher.0.finalize())
}

fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn open_plain(path: &Path) -> Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::custom_flags(
        &mut options,
        libc::O_NOFOLLOW | libc::O_NONBLOCK,
    );
    let file = options.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a plain file"));
    }
    Ok(file)
}

/// Reads a whole plain file without following a link at its end.
pub fn read_plain(path: &Path, most: u64) -> Result<Vec<u8>> {
    let file = open_plain(path)?;
    let size = file.metadata()?.len();
    let mut bytes = Vec::with_capacity(usize::try_from(size.min(most)).unwrap_or(0));
    file.take(most + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > most {
        return Err(Error::new(ErrorKind::FileTooLarge, "the file is too large"));
    }
    Ok(bytes)
}

fn owner_only_folder(folder: &Path) -> Result<()> {
    std::fs::create_dir_all(folder)?;
    if !std::fs::symlink_metadata(folder)?.is_dir() {
        return Err(Error::new(ErrorKind::NotADirectory, "not a folder"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

impl Cache {
    /// Opens the folder and drops what another engine version left there.
    pub fn open(folder: PathBuf, key: [u8; 32], engine: &Engine) -> Result<Self> {
        owner_only_folder(&folder)?;
        let cache = Self {
            folder,
            key,
            engine: engine_id(engine),
        };
        for (path, _, _) in cache.files()? {
            let current = path
                .file_stem()
                .and_then(|stem| stem.to_str())
                .is_some_and(|stem| stem.ends_with(&self::short(&cache.engine)));
            if !current || path.extension().is_none_or(|end| end != EXTENSION) {
                std::fs::remove_file(path).unwrap_or_default();
            }
        }
        Ok(cache)
    }

    fn files(&self) -> Result<Vec<(PathBuf, u64, SystemTime)>> {
        let mut files = Vec::new();
        for entry in std::fs::read_dir(&self.folder)? {
            let entry = entry?;
            let about = entry.metadata()?;
            if !about.is_dir() {
                let made = about.modified().unwrap_or(SystemTime::UNIX_EPOCH);
                files.push((entry.path(), about.len(), made));
            }
        }
        Ok(files)
    }

    pub fn path(&self, sha256: &str) -> PathBuf {
        self.folder
            .join(format!("{sha256}-{}.{EXTENSION}", short(&self.engine)))
    }

    fn mac(&self, sha256: &str, body: &[u8]) -> Result<Hmac<Sha256>> {
        let mut mac = Hmac::<Sha256>::new_from_slice(&self.key)
            .map_err(|error| Error::new(ErrorKind::InvalidInput, error.to_string()))?;
        mac.update(b"lattice.cwasm.v1\0");
        mac.update(sha256.as_bytes());
        mac.update(self.engine.as_bytes());
        mac.update(body);
        Ok(mac)
    }

    /// Gives the compiled form of the component with this checksum, if a trustworthy one exists.
    pub fn load(&self, engine: &Engine, sha256: &str) -> Option<Component> {
        if !is_sha256(sha256) {
            return None;
        }
        let path = self.path(sha256);
        let bytes = read_plain(&path, MAX_COMPILED_BYTES)
            .inspect_err(|error| {
                if error.kind() != ErrorKind::NotFound {
                    std::fs::remove_file(&path).unwrap_or_default();
                }
            })
            .ok()?;
        let component = self.accept(engine, sha256, &bytes);
        if component.is_none() {
            std::fs::remove_file(&path).unwrap_or_default();
        }
        component
    }

    fn accept(&self, engine: &Engine, sha256: &str, bytes: &[u8]) -> Option<Component> {
        let (tag, body) = bytes.split_at_checked(TAG_BYTES)?;
        self.mac(sha256, body).ok()?.verify_slice(tag).ok()?;
        // SAFETY: the HMAC over these exact bytes shows that this installation serialized them with an engine of the same version, processor and settings.
        unsafe { Component::deserialize(engine, body) }.ok()
    }

    /// Keeps a compiled component for later.
    pub fn save(&self, sha256: &str, component: &Component) -> Result<()> {
        if !is_sha256(sha256) {
            return Err(ErrorKind::InvalidInput.into());
        }
        let body = component
            .serialize()
            .map_err(|error| Error::other(error.to_string()))?;
        let tag = self.mac(sha256, &body)?.finalize().into_bytes();
        let path = self.path(sha256);
        let partial = path.with_extension(format!("{}.part", std::process::id()));
        std::fs::remove_file(&partial).unwrap_or_default();
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let written = options.open(&partial).and_then(|mut file| {
            file.write_all(&tag)?;
            file.write_all(&body)?;
            file.sync_all()
        });
        if let Err(error) = written.and_then(|()| std::fs::rename(&partial, &path)) {
            std::fs::remove_file(&partial).unwrap_or_default();
            return Err(error);
        }
        self.shrink(&path)
    }

    fn shrink(&self, keep: &Path) -> Result<()> {
        let mut files = self.files()?;
        files.sort_by_key(|(_, _, made)| *made);
        let mut total: u64 = files.iter().map(|(_, size, _)| size).sum();
        for (path, size, _) in files {
            if total <= MAX_CACHE_BYTES {
                break;
            }
            if path != keep && std::fs::remove_file(path).is_ok() {
                total -= size;
            }
        }
        Ok(())
    }
}

fn short(engine: &str) -> &str {
    engine.get(..16).unwrap_or(engine)
}
