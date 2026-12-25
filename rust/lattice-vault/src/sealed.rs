//! Files and byte strings sealed with XChaCha20-Poly1305 in one-mebibyte frames.
//!
//! A sealed file starts with `LATSEAL1`, the name of its key, a random nonce prefix and nothing
//! else in the clear. Every frame is bound to the header, its position and the caller's context,
//! so frames cannot be cut off, reordered or moved to another place.

use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

use chacha20poly1305::aead::generic_array::GenericArray;
use chacha20poly1305::aead::stream::{
    DecryptorBE32, EncryptorBE32, NewStream, StreamBE32, StreamPrimitive,
};
use chacha20poly1305::aead::{KeyInit, Payload};
use chacha20poly1305::XChaCha20Poly1305;

use crate::error::io as io_error;
use crate::secret::{random, KeyId};
use crate::{Key, VaultError};

pub const MAGIC: &[u8; 8] = b"LATSEAL1";
const PREFIX: usize = 19;
const HEADER: usize = 8 + 4 + PREFIX;
const FRAME: usize = 1024 * 1024;
const TAG: usize = 16;

fn cipher(key: &Key, header: &[u8]) -> XChaCha20Poly1305 {
    let file_key = key.derive(&header[12..], "lattice.sealed.file.v1");
    XChaCha20Poly1305::new(GenericArray::from_slice(file_key.bytes()))
}

fn bound(header: &[u8], context: &[u8]) -> Vec<u8> {
    let mut aad = header.to_vec();
    aad.extend_from_slice(context);
    aad
}

/// Seals what is written to it. Nothing is complete until [`SealedWriter::finish`] returns.
pub struct SealedWriter<W: Write> {
    inner: W,
    stream: EncryptorBE32<XChaCha20Poly1305>,
    aad: Vec<u8>,
    pending: Vec<u8>,
}

impl<W: Write> SealedWriter<W> {
    pub fn new(mut inner: W, key: &Key, context: &[u8]) -> io::Result<Self> {
        let mut header = [0u8; HEADER];
        header[..8].copy_from_slice(MAGIC);
        header[8..12].copy_from_slice(&key.id().0);
        header[12..].copy_from_slice(&random::<PREFIX>()?);
        inner.write_all(&header)?;
        Ok(Self {
            stream: EncryptorBE32::from_aead(
                cipher(key, &header),
                GenericArray::from_slice(&header[12..]),
            ),
            aad: bound(&header, context),
            inner,
            pending: Vec::new(),
        })
    }

    pub fn finish(mut self) -> io::Result<W> {
        let sealed = self
            .stream
            .encrypt_last(Payload {
                msg: &self.pending,
                aad: &self.aad,
            })
            .map_err(|_| io::Error::other("the last frame could not be sealed"))?;
        zeroize::Zeroize::zeroize(&mut self.pending);
        self.inner.write_all(&sealed)?;
        self.inner.flush()?;
        Ok(self.inner)
    }
}

impl<W: Write> Write for SealedWriter<W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.pending.len() == FRAME {
            let sealed = self
                .stream
                .encrypt_next(Payload {
                    msg: &self.pending,
                    aad: &self.aad,
                })
                .map_err(|_| io::Error::other("a frame could not be sealed"))?;
            self.inner.write_all(&sealed)?;
            self.pending.clear();
        }
        let taken = bytes.len().min(FRAME - self.pending.len());
        self.pending.extend_from_slice(&bytes[..taken]);
        Ok(taken)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Opens a sealed stream frame by frame. It never returns bytes whose frame did not check out.
pub struct SealedReader<R: Read> {
    inner: R,
    stream: Option<DecryptorBE32<XChaCha20Poly1305>>,
    aad: Vec<u8>,
    ready: Vec<u8>,
    taken: usize,
    ahead: Vec<u8>,
}

/// The start of a sealed stream, read before its key is known.
pub struct Header([u8; HEADER]);

impl Header {
    /// Returns nothing when the stream does not start like a sealed file.
    pub fn read(inner: &mut impl Read) -> io::Result<Option<Self>> {
        let mut header = [0u8; HEADER];
        let got = read_full(inner, &mut header)?;
        Ok((got == HEADER && header.starts_with(MAGIC)).then_some(Self(header)))
    }

    pub fn key_id(&self) -> KeyId {
        KeyId([self.0[8], self.0[9], self.0[10], self.0[11]])
    }
}

fn read_full(inner: &mut impl Read, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match inner.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(count) => filled += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

impl<R: Read> SealedReader<R> {
    pub fn new(mut inner: R, header: &Header, key: &Key, context: &[u8]) -> io::Result<Self> {
        let mut ahead = vec![0u8; FRAME + TAG];
        let got = read_full(&mut inner, &mut ahead)?;
        ahead.truncate(got);
        Ok(Self {
            stream: Some(DecryptorBE32::from_aead(
                cipher(key, &header.0),
                GenericArray::from_slice(&header.0[12..]),
            )),
            aad: bound(&header.0, context),
            inner,
            ready: Vec::new(),
            taken: 0,
            ahead,
        })
    }

    fn next_frame(&mut self) -> io::Result<bool> {
        let Some(mut stream) = self.stream.take() else {
            return Ok(false);
        };
        let mut following = vec![0u8; FRAME + TAG];
        let got = read_full(&mut self.inner, &mut following)?;
        following.truncate(got);
        let payload = Payload {
            msg: &self.ahead,
            aad: &self.aad,
        };
        let damaged = |_| {
            io::Error::from(VaultError::Damaged(
                "a frame does not match its seal".to_string(),
            ))
        };
        self.ready = if following.is_empty() {
            stream.decrypt_last(payload).map_err(damaged)?
        } else {
            let opened = stream.decrypt_next(payload).map_err(damaged)?;
            self.stream = Some(stream);
            opened
        };
        self.ahead = following;
        self.taken = 0;
        Ok(true)
    }
}

impl<R: Read> Read for SealedReader<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.taken == self.ready.len() {
            if !self.next_frame()? {
                return Ok(0);
            }
        }
        let count = out.len().min(self.ready.len() - self.taken);
        out[..count].copy_from_slice(&self.ready[self.taken..self.taken + count]);
        self.taken += count;
        Ok(count)
    }
}

/// Reads any part of a sealed file without opening the rest.
///
/// The last frame is checked first, so a file that was cut off is refused before anything of it
/// is used.
pub struct SealedFile<R: Read + Seek> {
    inner: R,
    stream: StreamBE32<XChaCha20Poly1305>,
    aad: Vec<u8>,
    size: u64,
    at: u64,
    frame: Option<(u64, Vec<u8>)>,
}

impl<R: Read + Seek> SealedFile<R> {
    pub fn new(mut inner: R, header: &Header, key: &Key, context: &[u8]) -> io::Result<Self> {
        let body = inner.seek(SeekFrom::End(0))?.saturating_sub(HEADER as u64);
        let frames = body.div_ceil((FRAME + TAG) as u64).max(1);
        let mut file = Self {
            inner,
            stream: StreamBE32::from_aead(
                cipher(key, &header.0),
                GenericArray::from_slice(&header.0[12..]),
            ),
            aad: bound(&header.0, context),
            size: body.saturating_sub(frames * TAG as u64),
            at: 0,
            frame: None,
        };
        file.load(frames - 1, true)?;
        Ok(file)
    }

    /// How many bytes the file holds once it is opened.
    pub fn size(&self) -> u64 {
        self.size
    }

    fn load(&mut self, frame: u64, last: bool) -> io::Result<()> {
        let damaged = || {
            io::Error::from(VaultError::Damaged(
                "a frame does not match its seal".into(),
            ))
        };
        let start = HEADER as u64 + frame * (FRAME + TAG) as u64;
        self.inner.seek(SeekFrom::Start(start))?;
        let mut stored = vec![0u8; FRAME + TAG];
        let got = read_full(&mut self.inner, &mut stored)?;
        stored.truncate(got);
        let position = u32::try_from(frame).map_err(|_| damaged())?;
        let payload = Payload {
            msg: &stored,
            aad: &self.aad,
        };
        let plain = self
            .stream
            .decrypt(position, last, payload)
            .map_err(|_| damaged())?;
        self.frame = Some((frame, plain));
        Ok(())
    }
}

impl<R: Read + Seek> Read for SealedFile<R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() || self.at >= self.size {
            return Ok(0);
        }
        let wanted = self.at / FRAME as u64;
        if self
            .frame
            .as_ref()
            .is_none_or(|(frame, _)| *frame != wanted)
        {
            self.load(wanted, wanted == (self.size - 1) / FRAME as u64)?;
        }
        let ready = self.frame.as_ref().map_or(&[][..], |(_, plain)| plain);
        let from = (self.at % FRAME as u64) as usize;
        let count = out.len().min(ready.len().saturating_sub(from));
        out[..count].copy_from_slice(&ready[from..from + count]);
        self.at += count as u64;
        Ok(count)
    }
}

impl<R: Read + Seek> Seek for SealedFile<R> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let place = match to {
            SeekFrom::Start(at) => Some(at),
            SeekFrom::End(by) => self.size.checked_add_signed(by),
            SeekFrom::Current(by) => self.at.checked_add_signed(by),
        };
        self.at = place.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}

/// Whether these bytes start like a sealed file.
pub fn is_sealed(bytes: &[u8]) -> bool {
    bytes.len() >= HEADER && bytes.starts_with(MAGIC)
}

pub fn seal(key: &Key, context: &[u8], plain: &[u8]) -> Result<Vec<u8>, VaultError> {
    let mut writer = SealedWriter::new(Vec::with_capacity(plain.len() + 64), key, context)
        .map_err(|error| VaultError::Io(error.to_string()))?;
    writer
        .write_all(plain)
        .and_then(|()| writer.finish())
        .map_err(|error| VaultError::Io(error.to_string()))
}

pub fn open(key: &Key, context: &[u8], sealed: &[u8]) -> Result<Vec<u8>, VaultError> {
    let mut rest = sealed;
    let header = Header::read(&mut rest)
        .ok()
        .flatten()
        .ok_or_else(|| VaultError::Damaged("the seal has no header".into()))?;
    if header.key_id() != key.id() {
        return Err(VaultError::WrongKey);
    }
    let mut plain = Vec::with_capacity(sealed.len());
    SealedReader::new(rest, &header, key, context)
        .and_then(|mut reader| reader.read_to_end(&mut plain))
        .map_err(|_| VaultError::Damaged("the content does not match its seal".into()))?;
    Ok(plain)
}

/// Writes `bytes` beside `path` and moves them into place, so a crash leaves the old file.
pub fn replace(path: &Path, bytes: &[u8]) -> Result<(), VaultError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(|error| io_error("create", parent, &error))?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)
        .map_err(|error| io_error("write in", parent, &error))?;
    temp.write_all(bytes)
        .and_then(|()| temp.as_file().sync_all())
        .map_err(|error| io_error("write", path, &error))?;
    temp.persist(path)
        .map_err(|error| io_error("replace", path, &error.error))?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|folder| folder.sync_all())
        .map_err(|error| io_error("store", parent, &error))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_size_around_a_frame_comes_back() {
        let key = Key::random().unwrap();
        for size in [0, 1, FRAME - 1, FRAME, FRAME + 1, FRAME * 2, FRAME * 2 + 7] {
            let plain = (0..size).map(|at| (at % 251) as u8).collect::<Vec<_>>();
            let sealed = seal(&key, b"here", &plain).unwrap();
            assert!(is_sealed(&sealed));
            assert_eq!(open(&key, b"here", &sealed).unwrap(), plain, "{size}");
        }
    }

    #[test]
    fn a_change_a_cut_a_move_or_another_key_is_refused() {
        let key = Key::random().unwrap();
        let sealed = seal(&key, b"here", &vec![9u8; FRAME + 50]).unwrap();
        for at in [9, 20, HEADER, HEADER + FRAME / 2, sealed.len() - 1] {
            let mut changed = sealed.clone();
            changed[at] ^= 1;
            assert!(open(&key, b"here", &changed).is_err(), "{at}");
        }
        for keep in [HEADER, HEADER + FRAME + TAG, sealed.len() - 1] {
            assert!(open(&key, b"here", &sealed[..keep]).is_err(), "{keep}");
        }
        assert!(open(&key, b"there", &sealed).is_err());
        assert_eq!(
            open(&Key::random().unwrap(), b"here", &sealed),
            Err(VaultError::WrongKey)
        );
    }

    #[test]
    fn any_part_of_a_sealed_file_can_be_read_by_itself() {
        let key = Key::random().unwrap();
        for size in [0, 1, FRAME, FRAME + 1, FRAME * 2 + 7] {
            let plain = (0..size).map(|at| (at % 251) as u8).collect::<Vec<_>>();
            let sealed = seal(&key, b"here", &plain).unwrap();
            let open = |bytes: &[u8]| {
                let mut start = bytes;
                let header = Header::read(&mut start).unwrap().unwrap();
                SealedFile::new(io::Cursor::new(bytes.to_vec()), &header, &key, b"here")
            };
            let mut file = open(&sealed).unwrap();
            assert_eq!(file.size(), size as u64);
            for from in [size.saturating_sub(3), 0, size / 2] {
                file.seek(SeekFrom::Start(from as u64)).unwrap();
                let mut part = Vec::new();
                (&mut file)
                    .take(FRAME as u64 + 2)
                    .read_to_end(&mut part)
                    .unwrap();
                assert_eq!(part, plain[from..(from + FRAME + 2).min(size)]);
            }
            if size > FRAME {
                assert!(open(&sealed[..HEADER + FRAME + TAG]).is_err());
            }
        }
    }

    #[test]
    fn the_same_content_never_looks_the_same() {
        let key = Key::random().unwrap();
        let first = seal(&key, b"", b"a secret sentence").unwrap();
        let second = seal(&key, b"", b"a secret sentence").unwrap();
        assert_ne!(first[HEADER..], second[HEADER..]);
        assert!(!first
            .windows(6)
            .any(|window| window == b"secret".as_slice()));
    }
}
