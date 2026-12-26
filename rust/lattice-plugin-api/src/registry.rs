//! `pack-registry.bin`: everything the application needs to know about installed packs at start.
//!
//! Installing a pack reads and checks its manifest once and writes the result here. At start the
//! application reads this one file, checks one HMAC, and parses no JSON at all.
//!
//! ```text
//! header (128) | descriptor (512) for each pack, sorted by id | texts
//! ```
//!
//! Numbers are little-endian. The HMAC covers everything but itself.

use std::path::Path;

use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;

use crate::checksum::{damaged, unsuitable, BundleError, BundleResult, Checksum};
use crate::manifest::{Approval, Limits, Manifest, PackKind, Pool};

const MAGIC: &[u8; 8] = b"LATREG01";
const HEADER: usize = 128;
const DESCRIPTOR: usize = 512;
const TAG: usize = HEADER - 32;
const MAX_PACKS: usize = 4_096;
const MAX_BYTES: u64 = 256 * 1024 * 1024;

const ID: usize = 0;
const VERSION: usize = 64;
const DIGEST: usize = 96;
const ENTRY_SUM: usize = 128;
const FLAGS: usize = 160;
const MINOR: usize = 164;
const CAPABILITIES: usize = 168;
const LIMITS: usize = 172;
const ACTIONS: usize = 184;
const TEXTS: usize = 188;
const TEXT_COUNT: usize = 7;
const END: usize = TEXTS + TEXT_COUNT * 8;

/// Bits of [`Descriptor::capabilities`].
pub mod capability {
    pub const GRAPH: u32 = 1;
    pub const DOCUMENTS: u32 = 1 << 1;
    pub const HTTP: u32 = 1 << 2;
    pub const STORE: u32 = 1 << 3;
    pub const MODEL: u32 = 1 << 4;
    pub const DEVICES: u32 = 1 << 5;
    pub const LOOPBACK: u32 = 1 << 6;
    pub const STREAMS: u32 = 1 << 7;
    pub const CHILD_PROCESSES: u32 = 1 << 8;
    pub const GPU: u32 = 1 << 9;
    pub const INFERENCE: u32 = 1 << 10;
    pub const APPS: u32 = 1 << 11;
}

/// One installed pack, before it is written.
#[derive(Debug, Clone, PartialEq)]
pub struct Installed {
    pub manifest: Manifest,
    /// The bytes of `pack.json`.
    pub manifest_json: String,
    /// Checksum of the signed statement, which also names the folder.
    pub digest: Checksum,
    /// Path of the program inside that folder, and its checksum.
    pub entry: String,
    pub entry_sha256: Checksum,
    pub publisher: String,
}

fn capabilities(manifest: &Manifest) -> u32 {
    let declared = &manifest.capabilities;
    let native = declared.native.clone().unwrap_or_default();
    [
        (declared.graph, capability::GRAPH),
        (!declared.documents.is_empty(), capability::DOCUMENTS),
        (declared.http.is_some(), capability::HTTP),
        (declared.store.is_some(), capability::STORE),
        (declared.model, capability::MODEL),
        (!native.devices.is_empty(), capability::DEVICES),
        (native.loopback, capability::LOOPBACK),
        (!native.streams.is_empty(), capability::STREAMS),
        (
            !native.child_processes.is_empty(),
            capability::CHILD_PROCESSES,
        ),
        (native.gpu, capability::GPU),
        (!native.inference.is_empty(), capability::INFERENCE),
        (!native.apps.is_empty(), capability::APPS),
    ]
    .iter()
    .filter(|(set, _)| *set)
    .fold(0, |all, (_, bit)| all | bit)
}

fn number(value: usize) -> BundleResult<[u8; 4]> {
    u32::try_from(value)
        .map(u32::to_le_bytes)
        .map_err(|error| BundleError::Unsuitable(error.to_string()))
}

fn put(bytes: &mut [u8], at: usize, value: &[u8]) -> BundleResult {
    match bytes.get_mut(at..at + value.len()) {
        Some(place) => {
            place.copy_from_slice(value);
            Ok(())
        }
        None => unsuitable("a value does not fit into the registry"),
    }
}

fn tag(key: &[u8; 32], bytes: &[u8]) -> BundleResult<Hmac<Sha256>> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key)
        .map_err(|error| BundleError::Unsuitable(error.to_string()))?;
    mac.update(&bytes[..TAG]);
    mac.update(&bytes[HEADER..]);
    Ok(mac)
}

/// Writes the registry for these packs.
pub fn compile(packs: &[Installed], key: &[u8; 32]) -> BundleResult<Vec<u8>> {
    let mut order: Vec<&Installed> = packs.iter().collect();
    order.sort_by(|one, other| one.manifest.id.cmp(&other.manifest.id));
    let twice = order
        .windows(2)
        .any(|pair| pair[0].manifest.id == pair[1].manifest.id);
    if twice || order.len() > MAX_PACKS {
        return unsuitable("a pack is installed twice, or there are too many");
    }
    let mut bytes = vec![0; HEADER + order.len() * DESCRIPTOR];
    put(&mut bytes, 0, MAGIC)?;
    put(&mut bytes, 8, &number(order.len())?)?;
    for (at, pack) in order.iter().enumerate() {
        let manifest = &pack.manifest;
        let base = HEADER + at * DESCRIPTOR;
        let approval = manifest
            .actions
            .iter()
            .map(|action| manifest.approval(action))
            .max()
            .unwrap_or(Approval::A0);
        if manifest.id.len() >= VERSION - ID || manifest.version.len() > DIGEST - VERSION {
            return unsuitable("the name or version is too long");
        }
        put(&mut bytes, base + ID, manifest.id.as_bytes())?;
        put(&mut bytes, base + VERSION, manifest.version.as_bytes())?;
        put(&mut bytes, base + DIGEST, &pack.digest.0)?;
        put(&mut bytes, base + ENTRY_SUM, &pack.entry_sha256.0)?;
        let flags = [
            u8::from(manifest.kind == PackKind::Native),
            approval as u8,
            u8::from(manifest.example),
            match manifest.pool {
                None => 0,
                Some(Pool::Data) => 1,
                Some(Pool::Media) => 2,
            },
        ];
        put(&mut bytes, base + FLAGS, &flags)?;
        let limits = &manifest.limits;
        for (at, value) in [
            (MINOR, manifest.protocol.minor),
            (CAPABILITIES, capabilities(manifest)),
            (LIMITS, limits.memory_mib),
            (LIMITS + 4, limits.timeout_ms),
            (LIMITS + 8, limits.output_mib),
        ] {
            put(&mut bytes, base + at, &value.to_le_bytes())?;
        }
        put(&mut bytes, base + ACTIONS, &number(manifest.actions.len())?)?;
        let texts: [&str; TEXT_COUNT] = [
            &manifest.name.en,
            &manifest.name.ko,
            &manifest.description.en,
            &manifest.description.ko,
            &pack.manifest_json,
            &pack.entry,
            &pack.publisher,
        ];
        for (index, text) in texts.iter().enumerate() {
            let place = base + TEXTS + index * 8;
            let start = number(bytes.len())?;
            put(&mut bytes, place, &start)?;
            put(&mut bytes, place + 4, &number(text.len())?)?;
            bytes.extend_from_slice(text.as_bytes());
        }
    }
    let total = bytes.len();
    put(&mut bytes, 12, &number(total)?)?;
    let sum = tag(key, &bytes)?.finalize().into_bytes();
    put(&mut bytes, TAG, &sum)?;
    Ok(bytes)
}

/// The installed packs, as read at start.
#[derive(Clone)]
pub struct Registry {
    bytes: Vec<u8>,
    count: usize,
}

/// One pack in a [`Registry`]. Nothing is copied until somebody asks.
#[derive(Clone, Copy)]
pub struct Descriptor<'a> {
    registry: &'a Registry,
    base: usize,
}

impl Registry {
    pub fn empty() -> Self {
        Self {
            bytes: Vec::new(),
            count: 0,
        }
    }

    /// Reads the file in one go into memory that nobody else can change afterwards.
    pub fn open(path: &Path, key: &[u8; 32]) -> BundleResult<Self> {
        if std::fs::metadata(path)?.len() > MAX_BYTES {
            return damaged("the registry is too large");
        }
        Self::parse(std::fs::read(path)?, key)
    }

    /// Checks the HMAC first and then every reference, so reading a descriptor cannot fail.
    pub fn parse(bytes: Vec<u8>, key: &[u8; 32]) -> BundleResult<Self> {
        if bytes.len() < HEADER || !bytes.starts_with(MAGIC) {
            return damaged("this is not a registry");
        }
        if tag(key, &bytes)?.verify_slice(&bytes[TAG..HEADER]).is_err() {
            return damaged("the registry was changed");
        }
        let registry = Self { count: 0, bytes };
        let count = registry.number(8) as usize;
        let texts = HEADER + count.min(MAX_PACKS) * DESCRIPTOR;
        if count > MAX_PACKS
            || registry.number(12) as usize != registry.bytes.len()
            || registry.bytes.len() < texts
        {
            return damaged("the registry has another size");
        }
        let registry = Self { count, ..registry };
        let mut previous = "";
        for pack in registry.iter() {
            let id = pack.id();
            let whole = (0..TEXT_COUNT).all(|index| pack.checked_text(index, texts).is_some());
            if !whole || id <= previous || pack.version().is_empty() {
                return damaged("the registry holds an impossible entry");
            }
            previous = id;
        }
        Ok(registry)
    }

    fn number(&self, at: usize) -> u32 {
        self.bytes
            .get(at..at + 4)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(0, u32::from_le_bytes)
    }

    fn checksum(&self, at: usize) -> Checksum {
        self.bytes
            .get(at..at + 32)
            .and_then(|bytes| bytes.try_into().ok())
            .map_or(Checksum([0; 32]), Checksum)
    }

    fn short_text(&self, at: usize, most: usize) -> &str {
        let bytes = self.bytes.get(at..at + most).unwrap_or_default();
        let used = bytes.iter().position(|byte| *byte == 0).unwrap_or(most);
        std::str::from_utf8(&bytes[..used]).unwrap_or_default()
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Bytes that this registry keeps in memory.
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// All packs, sorted by id.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = Descriptor<'_>> {
        (0..self.count).map(|index| self.at(index))
    }

    fn at(&self, index: usize) -> Descriptor<'_> {
        Descriptor {
            registry: self,
            base: HEADER + index * DESCRIPTOR,
        }
    }

    pub fn get(&self, id: &str) -> Option<Descriptor<'_>> {
        let (mut from, mut to) = (0, self.count);
        while from < to {
            let middle = from + (to - from) / 2;
            let pack = self.at(middle);
            match pack.id().cmp(id) {
                std::cmp::Ordering::Equal => return Some(pack),
                std::cmp::Ordering::Less => from = middle + 1,
                std::cmp::Ordering::Greater => to = middle,
            }
        }
        None
    }
}

impl<'a> Descriptor<'a> {
    fn checked_text(&self, index: usize, first: usize) -> Option<&'a str> {
        let place = self.base + TEXTS + index * 8;
        let start = self.registry.number(place) as usize;
        let length = self.registry.number(place + 4) as usize;
        let bytes = self.registry.bytes.get(start..start.checked_add(length)?)?;
        (start >= first)
            .then(|| std::str::from_utf8(bytes).ok())
            .flatten()
    }

    fn text(&self, index: usize) -> &'a str {
        self.checked_text(index, 0).unwrap_or_default()
    }

    fn flag(&self, index: usize) -> u8 {
        self.registry
            .bytes
            .get(self.base + FLAGS + index)
            .copied()
            .unwrap_or(0)
    }

    pub fn id(&self) -> &'a str {
        self.registry.short_text(self.base + ID, VERSION - ID)
    }

    pub fn version(&self) -> &'a str {
        self.registry
            .short_text(self.base + VERSION, DIGEST - VERSION)
    }

    pub fn digest(&self) -> Checksum {
        self.registry.checksum(self.base + DIGEST)
    }

    pub fn entry_sha256(&self) -> Checksum {
        self.registry.checksum(self.base + ENTRY_SUM)
    }

    pub fn kind(&self) -> PackKind {
        if self.flag(0) == 0 {
            PackKind::Wasm
        } else {
            PackKind::Native
        }
    }

    /// The highest approval that one of its actions needs.
    pub fn approval(&self) -> Approval {
        match self.flag(1) {
            0 => Approval::A0,
            1 => Approval::A1,
            2 => Approval::A2,
            3 => Approval::A3,
            _ => Approval::A4,
        }
    }

    pub fn is_example(&self) -> bool {
        self.flag(2) != 0
    }

    pub fn pool(&self) -> Option<Pool> {
        match self.flag(3) {
            1 => Some(Pool::Data),
            2 => Some(Pool::Media),
            _ => None,
        }
    }

    pub fn protocol_minor(&self) -> u32 {
        self.registry.number(self.base + MINOR)
    }

    /// See [`capability`].
    pub fn capabilities(&self) -> u32 {
        self.registry.number(self.base + CAPABILITIES)
    }

    pub fn limits(&self) -> Limits {
        Limits {
            memory_mib: self.registry.number(self.base + LIMITS),
            timeout_ms: self.registry.number(self.base + LIMITS + 4),
            output_mib: self.registry.number(self.base + LIMITS + 8),
        }
    }

    pub fn action_count(&self) -> u32 {
        self.registry.number(self.base + ACTIONS)
    }

    pub fn name(&self, korean: bool) -> &'a str {
        self.text(usize::from(korean))
    }

    pub fn description(&self, korean: bool) -> &'a str {
        self.text(2 + usize::from(korean))
    }

    pub fn manifest_json(&self) -> &'a str {
        self.text(4)
    }

    /// Parses the whole manifest. Needed when the pack is used, not at start.
    pub fn manifest(&self) -> BundleResult<Manifest> {
        Manifest::parse(self.manifest_json().as_bytes())
            .map_err(|error| BundleError::Damaged(error.message))
    }

    /// Path of the program inside the pack's folder.
    pub fn entry(&self) -> &'a str {
        self.text(5)
    }

    pub fn publisher(&self) -> &'a str {
        self.text(6)
    }

    pub fn to_installed(&self) -> BundleResult<Installed> {
        Ok(Installed {
            manifest: self.manifest()?,
            manifest_json: self.manifest_json().into(),
            digest: self.digest(),
            entry: self.entry().into(),
            entry_sha256: self.entry_sha256(),
            publisher: self.publisher().into(),
        })
    }
}

const _: () = assert!(END <= DESCRIPTOR);
