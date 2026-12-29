use std::fs::File;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

const ALIGN: usize = 4096;
const SEQ_CHUNK: usize = 8 << 20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReadPlan {
    pub sequential_bytes: u64,
    pub blocks: u32,
    pub block_bytes: u64,
    pub budget: Duration,
}

impl Default for ReadPlan {
    fn default() -> Self {
        Self {
            sequential_bytes: 256 << 20,
            blocks: 64,
            block_bytes: 4 << 20,
            budget: Duration::from_secs(4),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StorageReadMeasurement {
    pub seq_read_gbps: Option<f32>,
    pub block_read_gbps: Option<f32>,
    pub bytes_read: u64,
    pub uncached: bool,
}

pub fn measure_uncached_read(path: &Path, plan: &ReadPlan) -> io::Result<StorageReadMeasurement> {
    let invalid = || io::Error::from(io::ErrorKind::InvalidInput);
    let block = align_down(usize::try_from(plan.block_bytes).map_err(|_| invalid())?).max(ALIGN);
    let capacity = block
        .max(SEQ_CHUNK)
        .checked_add(ALIGN - 1)
        .filter(|n| isize::try_from(*n).is_ok())
        .ok_or_else(invalid)?;
    let (file, uncached) = open_uncached(path)?;
    let length = file.metadata()?.len();
    let block_u64 = u64::try_from(block).unwrap_or(u64::MAX);
    if length < block_u64.saturating_mul(2) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "file is too small for a storage read measurement",
        ));
    }
    let half = plan.budget / 2;
    let mut storage = crate::scratch::Scratch::<u8>::zeroed(capacity);
    let start = storage.as_ptr().align_offset(ALIGN);
    if start >= ALIGN {
        return Err(invalid());
    }
    let sequential_limit = align_down_u64(length.min(plan.sequential_bytes));
    let (seq_bytes, seq_elapsed) = {
        let buffer = &mut storage[start..start + SEQ_CHUNK];
        read_sequential(&file, buffer, sequential_limit, half)?
    };
    let (block_bytes, block_elapsed) = {
        let buffer = &mut storage[start..start + block];
        read_blocks(&file, buffer, length, plan.blocks, half)?
    };
    Ok(StorageReadMeasurement {
        seq_read_gbps: gbps(seq_bytes, seq_elapsed),
        block_read_gbps: gbps(block_bytes, block_elapsed),
        bytes_read: seq_bytes.saturating_add(block_bytes),
        uncached,
    })
}

fn read_sequential(
    file: &File,
    buffer: &mut [u8],
    limit: u64,
    budget: Duration,
) -> io::Result<(u64, Duration)> {
    let started = Instant::now();
    let mut offset = 0u64;
    while offset < limit && started.elapsed() < budget {
        let remaining = (limit - offset).min(buffer.len() as u64) as usize;
        let read = read_at(file, &mut buffer[..remaining], offset)?;
        if read == 0 {
            break;
        }
        offset = offset.saturating_add(u64::try_from(read).unwrap_or(0));
    }
    Ok((offset, started.elapsed()))
}

fn read_blocks(
    file: &File,
    buffer: &mut [u8],
    length: u64,
    blocks: u32,
    budget: Duration,
) -> io::Result<(u64, Duration)> {
    let block = u64::try_from(buffer.len()).unwrap_or(u64::MAX);
    let slots = (length.saturating_sub(block) / ALIGN as u64).max(1);
    let mut state = length ^ 0x9e37_79b9_7f4a_7c15;
    let started = Instant::now();
    let mut total = 0u64;
    for _ in 0..blocks {
        if started.elapsed() >= budget {
            break;
        }
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let offset = (state >> 11) % slots * ALIGN as u64;
        total = total.saturating_add(u64::try_from(read_at(file, buffer, offset)?).unwrap_or(0));
    }
    Ok((total, started.elapsed()))
}

fn gbps(bytes: u64, elapsed: Duration) -> Option<f32> {
    let seconds = elapsed.as_secs_f64();
    (bytes > 0 && seconds > 0.0).then(|| (bytes as f64 / seconds / 1e9) as f32)
}

fn align_down(value: usize) -> usize {
    value / ALIGN * ALIGN
}

fn align_down_u64(value: u64) -> u64 {
    value / ALIGN as u64 * ALIGN as u64
}

#[cfg(unix)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(file, buffer, offset)
}

#[cfg(windows)]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(file, buffer, offset)
}

#[cfg(not(any(unix, windows)))]
fn read_at(file: &File, buffer: &mut [u8], offset: u64) -> io::Result<usize> {
    use std::io::{Read, Seek, SeekFrom};
    let mut handle = file;
    handle.seek(SeekFrom::Start(offset))?;
    handle.read(buffer)
}

#[cfg(target_os = "macos")]
fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    use std::os::fd::AsRawFd;

    let file = File::open(path)?;
    // SAFETY: `file` owns the descriptor for the duration of the call; F_NOCACHE only toggles a caching hint on it.
    let rc = unsafe { libc::fcntl(file.as_raw_fd(), libc::F_NOCACHE, 1) };
    Ok((file, rc != -1))
}

#[cfg(target_os = "linux")]
fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECT)
        .open(path)
    {
        Ok(file) => Ok((file, true)),
        Err(_) => {
            let file = File::open(path)?;
            // SAFETY: `file` owns the descriptor for the duration of the call; posix_fadvise only records an advisory hint.
            let rc =
                unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
            Ok((file, rc == 0))
        }
    }
}

#[cfg(windows)]
fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    use std::os::windows::fs::OpenOptionsExt;

    const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_NO_BUFFERING)
        .open(path)
    {
        Ok(file) => Ok((file, true)),
        Err(_) => Ok((File::open(path)?, false)),
    }
}

#[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
fn open_uncached(path: &Path) -> io::Result<(File, bool)> {
    Ok((File::open(path)?, false))
}

#[test]
fn checked_plan_and_partial_final_chunk() {
    let file = tempfile::NamedTempFile::new().unwrap();
    file.as_file().set_len((SEQ_CHUNK * 2) as u64).unwrap();
    for block_bytes in [isize::MAX as u64 + 1, u64::MAX] {
        let result = measure_uncached_read(
            file.path(),
            &ReadPlan {
                block_bytes,
                ..ReadPlan::default()
            },
        );
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidInput);
    }
    for limit in [ALIGN, SEQ_CHUNK + ALIGN] {
        let mut buf = vec![1; SEQ_CHUNK];
        let result = read_sequential(
            file.as_file(),
            &mut buf,
            limit as u64,
            Duration::from_secs(4),
        )
        .unwrap();
        assert_eq!(result.0, limit as u64);
        if limit == ALIGN {
            assert_eq!(buf[ALIGN], 1);
        }
    }
}
