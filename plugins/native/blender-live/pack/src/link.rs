//! The local socket of the add-on. It belongs to the user and has nothing to do with a network.

use std::path::{Path, PathBuf};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::de::DeserializeOwned;
use serde::Deserialize;
use serde_json::Value;

pub const PROTOCOL: &str = "lattice.blender.v1";

/// Where the add-on listens. Tests use a place of their own.
pub trait Place: Default {
    fn socket(&self) -> PathBuf;
}

/// The place that the add-on uses.
#[derive(Debug, Clone, Copy, Default)]
pub struct UsualPlace;

impl Place for UsualPlace {
    #[cfg(unix)]
    fn socket(&self) -> PathBuf {
        // SAFETY: the call takes nothing and cannot fail.
        let user = unsafe { libc::getuid() };
        PathBuf::from(format!("/tmp/lattice-blender-{user}/live.sock"))
    }

    #[cfg(not(unix))]
    fn socket(&self) -> PathBuf {
        PathBuf::new()
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Answer {
    Ok(Value),
    Error { code: String, message: String },
}

/// Reads an answer. Only codes that the add-on uses keep their meaning.
fn understood<T: DeserializeOwned>(line: &[u8]) -> PackResult<T> {
    let broken = |error: serde_json::Error| {
        PackError::new(
            ErrorCode::Unavailable,
            format!("Blender sent something unexpected: {error}"),
        )
    };
    match serde_json::from_slice(line).map_err(broken)? {
        Answer::Ok(value) => serde_json::from_value(value).map_err(broken),
        Answer::Error { code, message } => {
            let code = match code.as_str() {
                "invalid_input" => ErrorCode::InvalidInput,
                "not_found" => ErrorCode::NotFound,
                "conflict" => ErrorCode::Conflict,
                "unsupported" => ErrorCode::Unsupported,
                "limit_exceeded" => ErrorCode::LimitExceeded,
                _ => ErrorCode::Unavailable,
            };
            let message: String = message.chars().take(500).collect();
            Err(PackError::new(code, format!("Blender: {message}")))
        }
    }
}

#[cfg(unix)]
pub use unix::Link;

#[cfg(unix)]
mod unix {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::MetadataExt;
    use std::os::unix::net::UnixStream;
    use std::time::{Duration, Instant};

    use serde_json::json;

    use super::*;

    /// Largest answer. The add-on keeps below it.
    const MAX_ANSWER: usize = 32 * 1024 * 1024;
    const PATIENCE: Duration = Duration::from_secs(30);
    const LOOK: Duration = Duration::from_millis(100);

    /// A connection to the add-on.
    #[derive(Debug)]
    pub struct Link {
        stream: UnixStream,
    }

    fn missing(message: &str) -> PackError {
        PackError::new(ErrorCode::Unavailable, message)
    }

    /// The folder has to belong to this user, and nobody else may enter it. Otherwise somebody
    /// else could play the part of Blender.
    fn check_folder(folder: &Path) -> PackResult<()> {
        let state = std::fs::symlink_metadata(folder).map_err(|error| match error.kind() {
            ErrorKind::NotFound => missing(
                "Blender is not connected; install the add-on, enable it and keep Blender open",
            ),
            _ => missing("the application does not let packs reach Blender on this computer"),
        })?;
        // SAFETY: the call takes nothing and cannot fail.
        let user = unsafe { libc::getuid() };
        if state.is_dir() && state.uid() == user && state.mode() & 0o077 == 0 {
            Ok(())
        } else {
            Err(PackError::denied(
                "the folder of the add-on does not belong to this user alone",
            ))
        }
    }

    impl Link {
        pub fn open(path: &Path) -> PackResult<Self> {
            check_folder(path.parent().unwrap_or(path))?;
            let stream = UnixStream::connect(path).map_err(|error| match error.kind() {
                ErrorKind::PermissionDenied => {
                    missing("the application does not let packs reach Blender on this computer")
                }
                _ => missing(
                    "Blender is not connected; install the add-on, enable it and keep Blender open",
                ),
            })?;
            stream
                .set_read_timeout(Some(LOOK))
                .and_then(|()| stream.set_write_timeout(Some(PATIENCE)))
                .map_err(|error| PackError::internal(error.to_string()))?;
            Ok(Self { stream })
        }

        /// Sends one request and waits for its answer.
        pub fn call<T: DeserializeOwned>(
            &mut self,
            host: &dyn Host,
            call: &str,
            mut request: Value,
        ) -> PackResult<T> {
            request["protocol"] = json!(PROTOCOL);
            request["call"] = json!(call);
            let gone = |_| missing("the connection with Blender ended");
            self.stream
                .write_all(format!("{request}\n").as_bytes())
                .map_err(gone)?;
            let until = Instant::now() + PATIENCE;
            let mut line = Vec::new();
            let mut part = vec![0; 256 * 1024];
            loop {
                match self.stream.read(&mut part) {
                    Ok(0) => return Err(missing("the connection with Blender ended")),
                    Ok(count) => {
                        line.extend_from_slice(&part[..count]);
                        if line.last() == Some(&b'\n') {
                            return understood(&line);
                        }
                        if line.len() > MAX_ANSWER {
                            return Err(PackError::new(
                                ErrorCode::LimitExceeded,
                                "the answer of Blender is too large",
                            ));
                        }
                    }
                    Err(error)
                        if matches!(
                            error.kind(),
                            ErrorKind::WouldBlock | ErrorKind::TimedOut | ErrorKind::Interrupted
                        ) => {}
                    Err(error) => return Err(gone(error)),
                }
                if host.cancelled() {
                    return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
                }
                if Instant::now() > until {
                    return Err(PackError::new(
                        ErrorCode::TimedOut,
                        "Blender does not answer; it may be busy or show a dialog",
                    ));
                }
            }
        }
    }
}

/// Without local sockets there is no connection yet.
#[cfg(not(unix))]
#[derive(Debug)]
pub struct Link;

#[cfg(not(unix))]
impl Link {
    pub fn open(_path: &Path) -> PackResult<Self> {
        Err(PackError::new(
            ErrorCode::Unavailable,
            "the live link is not available on this system yet",
        ))
    }

    pub fn call<T: DeserializeOwned>(
        &mut self,
        _host: &dyn Host,
        _call: &str,
        _request: Value,
    ) -> PackResult<T> {
        understood(b"")
    }
}
