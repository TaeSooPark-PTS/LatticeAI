//! Which running program an approval is about, and whether it is still the same one.

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use serde::Serialize;

/// A running program. Numbers are used again after a program ends, so the start time belongs to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Target {
    pub pid: u32,
    pub name: String,
    pub program: String,
    pub started: u64,
}

/// Programs that keep secrets for others. Nobody needs a debugger in them.
const PROTECTED: &[&str] = &[
    "ssh-agent",
    "gpg-agent",
    "gnome-keyring-d",
    "keyboxd",
    "secd",
    "securityd",
    "kwalletd",
    "1password",
    "bitwarden",
    "keepassxc",
    "login",
    "sudo",
    "passwd",
    "lsass",
    "systemd",
    "launchd",
    "init",
];

fn missing(pid: u32) -> PackError {
    PackError::new(
        ErrorCode::NotFound,
        format!("there is no program {pid} that you own"),
    )
    .at("/pid")
}

/// Whether a debugger holds the program right now. True where the system does not tell.
pub fn is_held(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/status")).map_or(
        !cfg!(target_os = "linux"),
        |status| {
            status
                .lines()
                .filter_map(|line| line.strip_prefix("TracerPid:"))
                .any(|tracer| tracer.trim() != "0")
        },
    )
}

impl Target {
    /// Finds a program of this user.
    pub fn find(pid: u32) -> PackResult<Self> {
        if pid <= 1 {
            return Err(PackError::denied("this program belongs to the system").at("/pid"));
        }
        let target = look(pid)?;
        let name = target.name.to_lowercase();
        if PROTECTED
            .iter()
            .any(|protected| name.starts_with(protected))
        {
            return Err(PackError::denied(format!(
                "`{}` keeps secrets for other programs and is never debugged",
                target.name
            ))
            .at("/pid"));
        }
        if ancestors().contains(&pid) {
            return Err(PackError::denied("the application does not debug itself").at("/pid"));
        }
        Ok(target)
    }

    pub fn is_held(&self) -> bool {
        is_held(self.pid)
    }

    /// Fails when the number now belongs to another program.
    pub fn check_unchanged(&self) -> PackResult<()> {
        if look(self.pid)? == *self {
            Ok(())
        } else {
            Err(PackError::new(
                ErrorCode::Conflict,
                "the approved program ended and another one has its number now",
            )
            .at("/pid"))
        }
    }
}

#[cfg(target_os = "linux")]
fn look(pid: u32) -> PackResult<Target> {
    use std::os::unix::fs::MetadataExt;
    let folder = std::path::PathBuf::from(format!("/proc/{pid}"));
    let owner = std::fs::metadata(&folder).map_err(|_| missing(pid))?.uid();
    let own = std::fs::metadata("/proc/self")
        .map_err(|_| missing(pid))?
        .uid();
    if owner != own {
        return Err(missing(pid));
    }
    let stat = std::fs::read_to_string(folder.join("stat")).map_err(|_| missing(pid))?;
    let (head, rest) = stat.rsplit_once(')').ok_or_else(|| missing(pid))?;
    let started = rest
        .split_ascii_whitespace()
        .nth(19)
        .and_then(|field| field.parse().ok())
        .ok_or_else(|| missing(pid))?;
    let name = head.split_once('(').map_or("", |(_, name)| name).to_owned();
    let program = std::fs::read_link(folder.join("exe"))
        .map(|path| path.display().to_string())
        .map_err(|_| missing(pid))?;
    Ok(Target {
        pid,
        name,
        program,
        started,
    })
}

#[cfg(target_os = "linux")]
fn ancestors() -> Vec<u32> {
    let mut found = vec![std::process::id()];
    while let Some(pid) = found.last().copied().filter(|pid| *pid > 1) {
        let parent = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .ok()
            .and_then(|stat| {
                let (_, rest) = stat.rsplit_once(')')?;
                rest.split_ascii_whitespace().nth(1)?.parse().ok()
            });
        match parent {
            Some(parent) if !found.contains(&parent) => found.push(parent),
            _ => break,
        }
    }
    found
}

#[cfg(target_os = "macos")]
fn ps(pid: u32, column: &str) -> Option<String> {
    let output = std::process::Command::new("/bin/ps")
        .args(["-o", column, "-p", &pid.to_string()])
        .env_clear()
        .env("LC_ALL", "C")
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (!text.is_empty()).then_some(text)
}

#[cfg(target_os = "macos")]
fn look(pid: u32) -> PackResult<Target> {
    use sha2::Digest;
    let owner = ps(pid, "uid=").ok_or_else(|| missing(pid))?;
    if ps(std::process::id(), "uid=").as_deref() != Some(owner.as_str()) {
        return Err(missing(pid));
    }
    let program = ps(pid, "comm=").ok_or_else(|| missing(pid))?;
    let started = ps(pid, "lstart=").ok_or_else(|| missing(pid))?;
    let digest = sha2::Sha256::digest(started.as_bytes());
    let started = digest
        .iter()
        .take(8)
        .fold(0, |sum, byte| sum << 8 | u64::from(*byte));
    Ok(Target {
        pid,
        name: program.rsplit('/').next().unwrap_or_default().to_owned(),
        program,
        started,
    })
}

#[cfg(target_os = "macos")]
fn ancestors() -> Vec<u32> {
    let mut found = vec![std::process::id()];
    while let Some(pid) = found.last().copied().filter(|pid| *pid > 1) {
        match ps(pid, "ppid=").and_then(|parent| parent.parse().ok()) {
            Some(parent) if !found.contains(&parent) => found.push(parent),
            _ => break,
        }
    }
    found
}

#[cfg(windows)]
fn look(pid: u32) -> PackResult<Target> {
    drop(missing(pid));
    Err(PackError::unsupported(
        "Windows does not let a program in an AppContainer look into another program",
    ))
}

#[cfg(windows)]
fn ancestors() -> Vec<u32> {
    vec![std::process::id()]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn a_program_is_known_until_it_ends() -> Result<(), Box<dyn std::error::Error>> {
        let mut child = std::process::Command::new("/bin/sleep").arg("20").spawn()?;
        let target = loop {
            let target = Target::find(child.id())?;
            if target.program.ends_with("sleep") || target.name == "coreutils" {
                break target;
            }
        };
        assert_eq!(target.check_unchanged(), Ok(()));
        let other = Target {
            started: target.started + 1,
            ..target.clone()
        };
        assert!(other
            .check_unchanged()
            .is_err_and(|error| error.code == ErrorCode::Conflict));
        child.kill()?;
        child.wait()?;
        assert!(target.check_unchanged().is_err());
        Ok(())
    }

    #[test]
    fn the_system_and_the_application_are_off_limits() {
        for pid in [0, 1, std::process::id()] {
            assert!(Target::find(pid).is_err(), "{pid}");
        }
        assert!(Target::find(u32::MAX).is_err());
    }
}
