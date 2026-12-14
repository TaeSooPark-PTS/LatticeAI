use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

pub const TOUCH_STRIDE_WORDS: usize = 512;

#[derive(Debug)]
pub struct Ballast {
    words: Vec<u64>,
    state: u64,
}

impl Ballast {
    pub fn allocate(bytes: u64) -> Result<Self, String> {
        let words = usize::try_from(bytes.div_ceil(8))
            .map_err(|_| "ballast too large for this platform".to_string())?;
        let mut buffer: Vec<u64> = Vec::new();
        buffer
            .try_reserve_exact(words)
            .map_err(|err| format!("cannot reserve {bytes} bytes: {err}"))?;
        let mut state = 0x2545_f491_4f6c_dd1d_u64 ^ bytes;
        while buffer.len() < words {
            let block = (words - buffer.len()).min(16 << 20);
            if lattice_sys::memory().pressure == Some(lattice_sys::MemoryPressure::Critical) {
                return Err(format!(
                    "critical memory pressure after allocating {} bytes",
                    buffer.len() * 8
                ));
            }
            buffer.extend(std::iter::repeat_with(|| next(&mut state)).take(block));
            check_resident(std::process::id(), buffer.len() as u64 * 8)?;
        }
        Ok(Self {
            words: buffer,
            state,
        })
    }

    pub fn bytes(&self) -> u64 {
        (self.words.len() as u64) * 8
    }

    pub fn touch(&mut self) -> u64 {
        let mut checksum = 0u64;
        let mut index = 0usize;
        while index < self.words.len() {
            let value = self.words[index] ^ next(&mut self.state);
            self.words[index] = value;
            checksum = checksum.wrapping_add(value);
            index += TOUCH_STRIDE_WORDS;
        }
        std::hint::black_box(checksum)
    }

    pub fn distinct_ratio(&self, sample: usize) -> f64 {
        let take = sample.min(self.words.len());
        if take == 0 {
            return 0.0;
        }
        let distinct: std::collections::BTreeSet<u64> =
            self.words.iter().take(take).copied().collect();
        distinct.len() as f64 / take as f64
    }
}

fn check_resident(pid: u32, requested: u64) -> Result<(), String> {
    if let Some(facts) = lattice_sys::process_footprint(pid) {
        if facts.resident_bytes < requested {
            return Err(format!(
                "ballast resident bytes {} fell below requested {requested}",
                facts.resident_bytes
            ));
        }
    }
    Ok(())
}

fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    state.wrapping_mul(0x2545_f491_4f6c_dd1d)
}

pub fn hold(
    bytes: u64,
    duration: Option<Duration>,
    interval: Duration,
    mut ready: impl FnMut(u64),
) -> Result<(), String> {
    let memory = lattice_sys::memory();
    let available = memory
        .available
        .ok_or("available memory could not be measured")?
        .min(memory.budget_ceiling());
    if bytes > available {
        return Err(format!(
            "ballast needs {bytes} bytes, only {available} available"
        ));
    }
    let mut ballast = Ballast::allocate(bytes)?;
    ballast.touch();
    ready(ballast.bytes());
    let started = Instant::now();
    loop {
        if duration.is_some_and(|limit| started.elapsed() >= limit) {
            return Ok(());
        }
        let delay = duration.map_or(interval, |limit| {
            interval.min(limit.saturating_sub(started.elapsed()))
        });
        std::thread::sleep(delay);
        if lattice_sys::memory().pressure == Some(lattice_sys::MemoryPressure::Critical) {
            return Err("ballast stopped at critical system memory pressure".into());
        }
        ballast.touch();
    }
}

#[derive(Debug)]
pub struct BallastProcess {
    child: Child,
    pub bytes: u64,
}

impl BallastProcess {
    pub fn spawn(bytes: u64) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|err| format!("current_exe: {err}"))?;
        let child = Command::new(exe)
            .args(["ballast", "--bytes", &bytes.to_string()])
            .env("LATTICE_PERF_BALLAST_PARENT_PIPE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|err| format!("spawn ballast: {err}"))?;
        let mut process = Self { child, bytes };
        let stdout = process.child.stdout.take().ok_or("ballast has no stdout")?;
        let mut line = String::new();
        BufReader::new(stdout)
            .read_line(&mut line)
            .map_err(|err| format!("ballast handshake: {err}"))?;
        let held = line
            .trim()
            .strip_prefix("ready ")
            .and_then(|value| value.parse::<u64>().ok());
        if held == Some(bytes) {
            Ok(process)
        } else {
            Err(format!(
                "ballast did not confirm allocation of {bytes} bytes"
            ))
        }
    }

    pub fn check(&mut self) -> Result<(), String> {
        match self.child.try_wait().map_err(|e| e.to_string())? {
            None => check_resident(self.child.id(), self.bytes),
            Some(status) => Err(format!("ballast exited during measurement ({status})")),
        }
    }

    pub async fn until_exit(&mut self) -> String {
        loop {
            if let Err(error) = self.check() {
                return error;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
    }
}

impl Drop for BallastProcess {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
