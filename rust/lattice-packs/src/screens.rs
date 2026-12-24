//! The screen that a pack brings: plain files in its folder `ui`, signed with everything else.

use std::io::Write;
use std::path::{Path, PathBuf};

use lattice_plugin_api::bundle::is_safe_path;
use lattice_plugin_api::types::{ErrorCode, PackError, PackResult};
use serde::Serialize;

/// Folder of the screen inside a pack.
pub const FOLDER: &str = "ui";

/// First page of a screen.
pub const FIRST: &str = "index.html";

const MOST_FILES: usize = 64;
const MOST_BYTES: u64 = 4 * 1024 * 1024;

/// Where a screen is, and how much it costs to load.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Screen {
    /// Path on the origin that serves nothing but screens.
    pub url: String,
    /// Size of all its files after gzip.
    pub gzip_bytes: u64,
}

fn io(error: impl std::fmt::Display) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

/// Media type of a screen file. Other files are not served.
pub fn media_type(path: &str) -> Option<&'static str> {
    Some(match path.rsplit_once('.')?.1 {
        "html" => "text/html; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "woff2" => "font/woff2",
        _ => return None,
    })
}

fn files(folder: &Path, found: &mut Vec<PathBuf>) -> PackResult<()> {
    for entry in std::fs::read_dir(folder).map_err(io)? {
        let entry = entry.map_err(io)?;
        let kind = entry.file_type().map_err(io)?;
        if kind.is_dir() {
            files(&entry.path(), found)?;
        } else if kind.is_file() {
            found.push(entry.path());
        }
        if found.len() > MOST_FILES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                format!("a screen has at most {MOST_FILES} files"),
            ));
        }
    }
    Ok(())
}

/// The screen of the pack in `folder`, if it has one.
pub fn find(id: &str, folder: &Path) -> PackResult<Option<Screen>> {
    let folder = folder.join(FOLDER);
    if !folder.join(FIRST).is_file() {
        return Ok(None);
    }
    let mut found = Vec::new();
    files(&folder, &mut found)?;
    let (mut gzip_bytes, mut size) = (0, 0);
    for path in found {
        size += std::fs::metadata(&path).map_err(io)?.len();
        if size > MOST_BYTES {
            return Err(PackError::new(
                ErrorCode::LimitExceeded,
                "the screen is too large",
            ));
        }
        let content = std::fs::read(&path).map_err(io)?;
        let mut packed = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        packed.write_all(&content).map_err(io)?;
        gzip_bytes += packed.finish().map_err(io)?.len() as u64;
    }
    Ok(Some(Screen {
        url: format!("/plugins/{id}/{FIRST}"),
        gzip_bytes,
    }))
}

/// Reads one file of the screen in `folder`, never anything beside it.
pub fn read(folder: &Path, path: &str) -> PackResult<(&'static str, Vec<u8>)> {
    let missing = || PackError::new(ErrorCode::NotFound, "no such file");
    let media_type = media_type(path)
        .filter(|_| is_safe_path(path))
        .ok_or_else(missing)?;
    let folder = folder.join(FOLDER).canonicalize().map_err(|_| missing())?;
    let file = folder.join(path).canonicalize().map_err(|_| missing())?;
    if !file.starts_with(&folder) || !file.is_file() {
        return Err(missing());
    }
    Ok((media_type, std::fs::read(file).map_err(io)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_has_a_measured_size_and_limits() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(find("a", folder.path()).unwrap(), None);
        let ui = folder.path().join(FOLDER);
        std::fs::create_dir_all(ui.join("parts")).unwrap();
        std::fs::write(ui.join(FIRST), "a".repeat(10_000)).unwrap();
        let first = find("a", folder.path()).unwrap().unwrap();
        assert_eq!(first.url, "/plugins/a/index.html");
        assert!(first.gzip_bytes < 200, "{first:?}");
        std::fs::write(ui.join("parts/more.js"), "b").unwrap();
        let more = find("a", folder.path()).unwrap().unwrap();
        assert!(more.gzip_bytes > first.gzip_bytes);

        for index in 0..MOST_FILES {
            std::fs::write(ui.join(format!("{index}.js")), "").unwrap();
        }
        assert_eq!(
            find("a", folder.path()).unwrap_err().code,
            ErrorCode::LimitExceeded
        );
    }

    #[cfg(unix)]
    #[test]
    fn nothing_beside_the_screen_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let ui = folder.path().join(FOLDER);
        std::fs::create_dir_all(&ui).unwrap();
        std::fs::write(folder.path().join("pack.json"), "{}").unwrap();
        std::fs::write(ui.join("a.json"), "{}").unwrap();
        std::os::unix::fs::symlink(folder.path().join("pack.json"), ui.join("link.json")).unwrap();
        assert_eq!(read(folder.path(), "a.json").unwrap().0, "application/json");
        for path in [
            "../pack.json",
            "link.json",
            "b.json",
            "a",
            "/etc/hosts.json",
        ] {
            assert!(read(folder.path(), path).is_err(), "{path}");
        }
    }
}
