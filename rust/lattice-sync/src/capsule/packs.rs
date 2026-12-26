//! Pieces of content in pack files, and the index that finds them.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use hmac::{Hmac, KeyInit, Mac};
use lattice_vault::{sealed, Key};
use sha2::Sha256;
use zeroize::Zeroizing;

use super::{
    failed, remove_file, sync_folder, unseal, CapsuleError, Result, CHUNK_CONTEXT, INDEX,
    INDEX_CONTEXT, PACKS,
};
use crate::Id;

/// The largest piece, also what is cut from a database at once.
pub(super) const PIECE: usize = 256 * 1024;

const PACK: u64 = 64 * 1024 * 1024;
const ENTRY: usize = 32 + 4 + 8 + 4;
const LENGTH: u64 = 4;
/// What a seal adds to a piece, with room to spare.
const LARGEST: usize = PIECE + 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Place {
    pack: u32,
    offset: u64,
    length: u32,
}

#[derive(Default)]
pub(super) struct Index(HashMap<Id, Place>);

pub(super) fn name_of(names: &Key, plain: &[u8]) -> Result<Id> {
    let mut mac = Hmac::<Sha256>::new_from_slice(names.bytes())
        .map_err(|error| CapsuleError::Io(error.to_string()))?;
    mac.update(plain);
    Ok(mac.finalize().into_bytes().into())
}

fn pack_path(folder: &Path, number: u32) -> PathBuf {
    folder.join(PACKS).join(format!("{number:08}.pack"))
}

fn pack_numbers(folder: &Path) -> Result<Vec<u32>> {
    let packs = folder.join(PACKS);
    let mut numbers = Vec::new();
    for entry in std::fs::read_dir(&packs).map_err(failed("read", &packs))? {
        let path = entry.map_err(failed("read", &packs))?.path();
        let number = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .and_then(|stem| stem.parse().ok());
        if let (Some(number), Some("pack")) = (number, path.extension().and_then(|e| e.to_str())) {
            numbers.push(number);
        }
    }
    numbers.sort_unstable();
    Ok(numbers)
}

/// Walks through the sealed pieces of one pack.
fn for_each_record(
    folder: &Path,
    number: u32,
    mut each: impl FnMut(Place, &[u8]) -> Result<()>,
) -> Result<()> {
    let path = pack_path(folder, number);
    let file = File::open(&path).map_err(failed("open", &path))?;
    let size = file.metadata().map_err(failed("read", &path))?.len();
    let mut input = BufReader::with_capacity(1 << 20, file);
    let mut offset = 0;
    while offset < size {
        let mut length = [0u8; LENGTH as usize];
        input
            .read_exact(&mut length)
            .map_err(failed("read", &path))?;
        let length = u32::from_le_bytes(length);
        let mut stored = vec![0u8; checked_length(length, number)?];
        input
            .read_exact(&mut stored)
            .map_err(failed("read", &path))?;
        let place = Place {
            pack: number,
            offset,
            length,
        };
        each(place, &stored)?;
        offset += LENGTH + u64::from(length);
    }
    Ok(())
}

fn checked_length(length: u32, pack: u32) -> Result<usize> {
    usize::try_from(length)
        .ok()
        .filter(|length| *length <= LARGEST)
        .ok_or_else(|| CapsuleError::Damaged(format!("pack {pack} has a piece of {length} bytes")))
}

/// What a check of all packs found.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Walked {
    pub pieces: u64,
    pub damaged: u64,
}

impl Index {
    /// Reads the index. Packs that it does not know were finished by a run that ended early, or the
    /// index itself was lost, so their pieces are read and taken in.
    pub(super) fn load(folder: &Path, key: &Key, names: &Key) -> Result<Self> {
        let path = folder.join(INDEX);
        let mut index = match std::fs::read(&path) {
            Ok(stored) => unseal(key, INDEX_CONTEXT, &stored, "the index")
                .ok()
                .and_then(|plain| Self::decode(&plain))
                .unwrap_or_default(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Self::default(),
            Err(error) => return Err(failed("read", &path)(error)),
        };
        let mut known: Vec<u32> = index.0.values().map(|place| place.pack).collect();
        known.sort_unstable();
        known.dedup();
        let new: Vec<u32> = pack_numbers(folder)?
            .into_iter()
            .filter(|number| known.binary_search(number).is_err())
            .collect();
        for number in &new {
            let read = for_each_record(folder, *number, |place, stored| {
                if let Ok(plain) = unseal(key, CHUNK_CONTEXT, stored, "a piece") {
                    let plain = Zeroizing::new(plain);
                    index.0.entry(name_of(names, &plain)?).or_insert(place);
                }
                Ok(())
            });
            // WHY: a torn pack still gives the pieces before its end, and a check names the rest.
            match read {
                Err(CapsuleError::Damaged(_) | CapsuleError::Io(_)) | Ok(()) => {}
                Err(error) => return Err(error),
            }
        }
        if !new.is_empty() {
            index.store(folder, key)?;
        }
        Ok(index)
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        let (entries, []) = bytes.as_chunks::<ENTRY>() else {
            return None;
        };
        let entries = entries.iter().map(|entry| {
            let id = entry[..32].try_into().ok()?;
            let place = Place {
                pack: u32::from_le_bytes(entry[32..36].try_into().ok()?),
                offset: u64::from_le_bytes(entry[36..44].try_into().ok()?),
                length: u32::from_le_bytes(entry[44..48].try_into().ok()?),
            };
            Some((id, place))
        });
        entries.collect::<Option<HashMap<_, _>>>().map(Self)
    }

    pub(super) fn encode(&self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.0.len() * ENTRY);
        for (id, place) in &self.0 {
            bytes.extend_from_slice(id);
            bytes.extend_from_slice(&place.pack.to_le_bytes());
            bytes.extend_from_slice(&place.offset.to_le_bytes());
            bytes.extend_from_slice(&place.length.to_le_bytes());
        }
        bytes
    }

    pub(super) fn store(&self, folder: &Path, key: &Key) -> Result<()> {
        let stored = sealed::seal(key, INDEX_CONTEXT, &self.encode())?;
        sealed::replace(&folder.join(INDEX), &stored).map_err(Into::into)
    }

    pub(super) fn len(&self) -> usize {
        self.0.len()
    }

    pub(super) fn get(&self, id: &Id) -> Option<Place> {
        self.0.get(id).copied()
    }

    pub(super) fn stored_bytes(&self, folder: &Path) -> Result<u64> {
        let mut bytes = 0;
        for number in pack_numbers(folder)? {
            let path = pack_path(folder, number);
            bytes += path.metadata().map_err(failed("read", &path))?.len();
        }
        Ok(bytes)
    }

    /// Opens every piece in every pack and compares it with its name.
    pub(super) fn verify(
        &self,
        folder: &Path,
        key: &Key,
        names: &Key,
        mut each: impl FnMut(u64) -> Result<()>,
    ) -> Result<(Walked, HashSet<Id>)> {
        let mut read = Walked::default();
        let mut whole = HashSet::new();
        for number in pack_numbers(folder)? {
            let walked = for_each_record(folder, number, |place, stored| {
                read.pieces += 1;
                let plain = unseal(key, CHUNK_CONTEXT, stored, "a piece").map(Zeroizing::new);
                match plain.and_then(|plain| name_of(names, &plain)) {
                    Ok(id) => {
                        if self.get(&id) == Some(place) {
                            whole.insert(id);
                        }
                    }
                    Err(_) => read.damaged += 1,
                }
                each(LENGTH + u64::from(place.length))
            });
            match walked {
                Err(CapsuleError::Stopped) => return Err(CapsuleError::Stopped),
                Err(_) => read.damaged += 1,
                Ok(()) => {}
            }
        }
        Ok((read, whole))
    }

    /// Drops every piece that `live` does not name. A pack that is mostly gone is written anew.
    ///
    /// The new index is stored before the old packs go, so nothing is lost when this is cut off.
    pub(super) fn retain(
        &mut self,
        folder: &Path,
        key: &Key,
        live: impl Fn(&Id) -> bool,
    ) -> Result<()> {
        let mut kept: HashMap<u32, u64> = HashMap::new();
        self.0.retain(|id, place| {
            let stays = live(id);
            if stays {
                *kept.entry(place.pack).or_default() += LENGTH + u64::from(place.length);
            }
            stays
        });
        let mut moved = PackWriter::new(folder)?;
        let mut done = Vec::new();
        for number in pack_numbers(folder)? {
            let bytes = kept.get(&number).copied().unwrap_or(0);
            let path = pack_path(folder, number);
            let size = path.metadata().map_err(failed("read", &path))?.len();
            if bytes * 2 > size {
                continue;
            }
            done.push(path);
            if bytes == 0 {
                continue;
            }
            let here: HashMap<u64, Id> = self
                .0
                .iter()
                .filter(|(_, place)| place.pack == number)
                .map(|(id, place)| (place.offset, *id))
                .collect();
            for_each_record(folder, number, |place, stored| {
                if let Some(id) = here.get(&place.offset) {
                    moved.append(*id, stored)?;
                }
                Ok(())
            })?;
        }
        moved.finish(self)?;
        self.store(folder, key)?;
        done.iter().try_for_each(|path| remove_file(path))
    }
}

/// Reads pieces by name. It keeps the last pack open.
pub(super) struct Pieces<'a> {
    folder: &'a Path,
    index: &'a Index,
    key: &'a Key,
    names: &'a Key,
    open: Option<(u32, File)>,
}

impl<'a> Pieces<'a> {
    pub(super) fn new(folder: &'a Path, index: &'a Index, key: &'a Key, names: &'a Key) -> Self {
        Self {
            folder,
            index,
            key,
            names,
            open: None,
        }
    }

    pub(super) fn read(&mut self, id: &Id) -> Result<Zeroizing<Vec<u8>>> {
        let place = self
            .index
            .get(id)
            .ok_or_else(|| CapsuleError::Damaged("a piece is missing".into()))?;
        let path = pack_path(self.folder, place.pack);
        let mut file = match self.open.take() {
            Some((number, file)) if number == place.pack => file,
            _ => File::open(&path).map_err(failed("open", &path))?,
        };
        let mut stored = vec![0u8; checked_length(place.length, place.pack)?];
        file.seek(SeekFrom::Start(place.offset + LENGTH))
            .and_then(|_| file.read_exact(&mut stored))
            .map_err(failed("read", &path))?;
        self.open = Some((place.pack, file));
        let plain = Zeroizing::new(unseal(self.key, CHUNK_CONTEXT, &stored, "a piece")?);
        if name_of(self.names, &plain)? != *id {
            return Err(CapsuleError::Damaged("a piece has other content".into()));
        }
        Ok(plain)
    }
}

/// Writes sealed pieces to new packs.
pub(super) struct PackWriter {
    folder: PathBuf,
    next: u32,
    open: Option<(BufWriter<tempfile::NamedTempFile>, u64)>,
    waiting: Vec<(Id, Place)>,
    finished: Vec<(Id, Place)>,
}

impl PackWriter {
    pub(super) fn new(folder: &Path) -> Result<Self> {
        let last = pack_numbers(folder)?.last().copied().unwrap_or(0);
        Ok(Self {
            folder: folder.to_path_buf(),
            next: last + 1,
            open: None,
            waiting: Vec::new(),
            finished: Vec::new(),
        })
    }

    pub(super) fn append(&mut self, id: Id, stored: &[u8]) -> Result<()> {
        let packs = self.folder.join(PACKS);
        if self.open.is_none() {
            let file =
                tempfile::NamedTempFile::new_in(&packs).map_err(failed("write in", &packs))?;
            self.open = Some((BufWriter::with_capacity(1 << 20, file), 0));
        }
        let Some((file, size)) = self.open.as_mut() else {
            return Ok(());
        };
        let length = u32::try_from(stored.len())
            .map_err(|_| CapsuleError::Io("a piece is too large".into()))?;
        file.write_all(&length.to_le_bytes())
            .and_then(|()| file.write_all(stored))
            .map_err(failed("write in", &packs))?;
        self.waiting.push((
            id,
            Place {
                pack: self.next,
                offset: *size,
                length,
            },
        ));
        *size += LENGTH + u64::from(length);
        if *size >= PACK {
            self.close()?;
        }
        Ok(())
    }

    fn close(&mut self) -> Result<()> {
        let Some((file, _)) = self.open.take() else {
            return Ok(());
        };
        let path = pack_path(&self.folder, self.next);
        let file = file
            .into_inner()
            .map_err(|error| failed("write", &path)(error.into_error()))?;
        file.as_file().sync_all().map_err(failed("write", &path))?;
        file.persist_noclobber(&path)
            .map_err(|error| failed("write", &path)(error.error))?;
        self.finished.append(&mut self.waiting);
        self.next += 1;
        Ok(())
    }

    /// Stores the last pack and enters the pieces of all of them in `index`.
    pub(super) fn finish(mut self, index: &mut Index) -> Result<()> {
        self.close()?;
        sync_folder(&self.folder.join(PACKS))?;
        index.0.extend(self.finished);
        Ok(())
    }
}
