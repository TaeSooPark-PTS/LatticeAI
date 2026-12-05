use std::fs;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use lattice_harness_api::{HarnessError, HarnessResult};
use lattice_ipc_proto::{SOCKET_DIR_MODE, SOCKET_MODE};
use tokio::net::{UnixListener, UnixStream};

use lattice_ipc_proto::fsutil::{ensure_private_dir, storage};

pub(crate) type Stream = UnixStream;

pub(crate) async fn connect(path: &Path) -> io::Result<Stream> {
    Stream::connect(path).await
}

pub(crate) fn credentials(stream: &Stream) -> io::Result<(u32, u32)> {
    let cred = stream.peer_cred()?;
    let pid = cred
        .pid()
        .and_then(|pid| u32::try_from(pid).ok())
        .filter(|pid| *pid > 0)
        .ok_or_else(|| io::Error::new(io::ErrorKind::PermissionDenied, "peer pid unavailable"))?;
    Ok((pid, cred.uid()))
}

pub(crate) struct Listener {
    inner: UnixListener,
    path: PathBuf,
    inode: (u64, u64),
}

impl Listener {
    pub(crate) fn bind(path: &Path, own_uid: u32) -> HarnessResult<Self> {
        let parent = path
            .parent()
            .ok_or_else(|| HarnessError::invalid("socket path has no parent directory"))?;
        ensure_private_dir(parent, SOCKET_DIR_MODE, own_uid)?;
        clear_stale_socket(path, own_uid)?;
        let listener = UnixListener::bind(path)
            .map_err(|error| storage(&format!("bind {}", path.display()), error))?;
        fs::set_permissions(path, fs::Permissions::from_mode(SOCKET_MODE))
            .map_err(|error| storage(&format!("chmod {}", path.display()), error))?;
        let inode = fs::symlink_metadata(path)
            .map(|metadata| (metadata.dev(), metadata.ino()))
            .map_err(|error| storage(&format!("inspect {}", path.display()), error))?;
        Ok(Self {
            inner: listener,
            path: path.to_path_buf(),
            inode,
        })
    }

    pub(crate) async fn accept(&mut self) -> io::Result<Stream> {
        self.inner.accept().await.map(|(stream, _)| stream)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let still_ours = fs::symlink_metadata(&self.path)
            .map(|metadata| (metadata.dev(), metadata.ino()) == self.inode)
            .unwrap_or(false);
        if still_ours {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn clear_stale_socket(path: &Path, own_uid: u32) -> HarnessResult<()> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(storage(&format!("inspect {}", path.display()), error)),
    };
    if !metadata.file_type().is_socket() {
        return Err(HarnessError::invalid(format!(
            "{} exists and is not a socket",
            path.display()
        )));
    }
    if metadata.uid() != own_uid {
        return Err(HarnessError::denied(
            "ipc",
            format!("{} is owned by another user", path.display()),
        ));
    }
    if std::os::unix::net::UnixStream::connect(path).is_ok() {
        return Err(HarnessError::invalid(format!(
            "{} is already served by a live process",
            path.display()
        )));
    }
    fs::remove_file(path).map_err(|error| storage(&format!("unlink {}", path.display()), error))
}
