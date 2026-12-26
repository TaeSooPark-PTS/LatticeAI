//! Tells the daemon that was built with this host from any other program.
//!
//! The check is a digest of the file, so it needs no signature and works with
//! ad-hoc signed and unsigned builds.

use std::fmt;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;

use sha2::{Digest, Sha256};

/// The SHA-256 digest that the daemon's file must have.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgramPin([u8; 32]);

impl ProgramPin {
    /// The digest from `LATTICE_EGRESSD_SHA256` when this crate was built.
    pub fn built_in() -> Option<Self> {
        option_env!("LATTICE_EGRESSD_SHA256").and_then(Self::parse)
    }

    /// Reads 64 hexadecimal digits.
    pub fn parse(text: &str) -> Option<Self> {
        let digits = text.trim().as_bytes();
        if digits.len() != 64 {
            return None;
        }
        let mut digest = [0u8; 32];
        for (byte, pair) in digest.iter_mut().zip(digits.as_chunks::<2>().0) {
            let high = char::from(pair[0]).to_digit(16)?;
            let low = char::from(pair[1]).to_digit(16)?;
            *byte = u8::try_from(high * 16 + low).ok()?;
        }
        Some(Self(digest))
    }

    /// The digest of a file as it is now.
    pub fn of_file(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let mut hasher = Sha256::new();
        let mut buffer = vec![0u8; 64 * 1024];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                return Ok(Self(hasher.finalize().into()));
            }
            hasher.update(&buffer[..read]);
        }
    }

    pub(super) fn matches(self, path: &Path) -> bool {
        Self::of_file(path).is_ok_and(|found| found == self)
    }

    /// Whether the running process was started from the pinned file.
    ///
    /// Linux can read the image of the process itself, once the process no
    /// longer shows the image of this one. Elsewhere the file is read once
    /// more, which shows a file that was replaced while it started.
    pub(super) fn matches_process(self, pid: u32, path: &Path) -> bool {
        #[cfg(target_os = "linux")]
        {
            let _ = path;
            let image = format!("/proc/{pid}/exe");
            wait_for_own_image(Path::new(&image));
            self.matches(Path::new(&image))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = pid;
            self.matches(path)
        }
    }
}

/// Waits until a new process shows its own program.
#[cfg(target_os = "linux")]
fn wait_for_own_image(image: &Path) {
    use std::os::unix::fs::MetadataExt;
    use std::time::{Duration, Instant};

    let file = |path: &Path| {
        let found = std::fs::metadata(path).ok()?;
        Some((found.dev(), found.ino()))
    };
    let own = file(Path::new("/proc/self/exe"));
    let deadline = Instant::now() + Duration::from_secs(1);
    // WHY: Linux wakes the parent of a new process just before it swaps the image.
    while own.is_some() && file(image) == own && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(1));
    }
}

impl fmt::Display for ProgramPin {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .iter()
            .try_for_each(|byte| write!(formatter, "{byte:02x}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pin_is_a_whole_digest_and_changes_with_the_file() {
        let folder = tempfile::tempdir().expect("folder");
        let path = folder.path().join("daemon");
        std::fs::write(&path, b"abc").expect("write");
        let pin = ProgramPin::of_file(&path).expect("digest");
        let text = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(pin.to_string(), text);
        assert_eq!(ProgramPin::parse(&text.to_uppercase()), Some(pin));
        assert!(pin.matches(&path));
        std::fs::write(&path, b"abd").expect("write");
        assert!(!pin.matches(&path));
        assert!(!pin.matches(&folder.path().join("missing")));
        for broken in ["", "ba78", &text[1..], &text.replace('b', "g")] {
            assert_eq!(ProgramPin::parse(broken), None, "{broken}");
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_process_that_just_started_is_known_by_its_own_program() {
        let program = Path::new("/bin/sleep");
        let pin = ProgramPin::of_file(program).expect("digest");
        std::thread::scope(|scope| {
            for _ in 0..8 {
                scope.spawn(|| {
                    for _ in 0..250 {
                        let mut child = std::process::Command::new(program)
                            .arg("30")
                            .spawn()
                            .expect("child");
                        let known = pin.matches_process(child.id(), program);
                        child.kill().expect("kill");
                        child.wait().expect("wait");
                        assert!(known);
                    }
                });
            }
        });
    }
}
