//! Puts a file back exactly as it was, or leaves it alone when that would lose someone's work.

use std::io::{Error, ErrorKind, Read, Write};
use std::path::{Path, PathBuf};

use lattice_base::runtime::sha256_bytes;

pub(super) const KEEP_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// One write of a run: what the file held before, and what it was meant to hold after.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Change {
    pub id: i64,
    pub path: PathBuf,
    /// The first folder the write had to create.
    pub new_dir: Option<PathBuf>,
    pub before: Option<Vec<u8>>,
    /// The digest of the finished write.
    pub after: Option<String>,
    /// All bytes of a write that was not seen to finish.
    pub intended: Option<Vec<u8>>,
}

impl Change {
    /// Whether `held` is what this write left behind, finished or cut short.
    fn left(&self, held: Option<&[u8]>) -> bool {
        if held == self.before.as_deref() {
            return true;
        }
        match (held, &self.after, &self.intended) {
            (Some(held), Some(after), _) => sha256_bytes(held) == *after,
            (Some(held), None, Some(intended)) => intended.starts_with(held),
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Origin<'a> {
    /// Every byte since the first write came from the run.
    Reachable(Option<&'a [u8]>),
    /// Someone else changed the file, during the run or after it.
    MovedOn,
}

/// Follows the writes of one file back from what it holds now. `changes` are in the order they ran.
pub(super) fn origin<'a>(changes: &'a [Change], held: Option<&[u8]>) -> Origin<'a> {
    let Some(first) = changes.first() else {
        return Origin::MovedOn;
    };
    if held == first.before.as_deref() {
        return Origin::Reachable(first.before.as_deref());
    }
    let mut held = held;
    for change in changes.iter().rev() {
        if !change.left(held) {
            return Origin::MovedOn;
        }
        held = change.before.as_deref();
    }
    Origin::Reachable(first.before.as_deref())
}

/// What a regular file holds, or `None` when nothing is there. A link is never followed.
pub(super) fn held(path: &Path) -> std::io::Result<Option<Vec<u8>>> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    if !meta.is_file() {
        return Err(Error::new(ErrorKind::InvalidInput, "not a regular file"));
    }
    if meta.len() > KEEP_MAX_BYTES {
        return Err(Error::new(
            ErrorKind::FileTooLarge,
            "too large to keep a copy",
        ));
    }
    let mut bytes = Vec::new();
    std::fs::File::open(path)?
        .take(KEEP_MAX_BYTES + 1)
        .read_to_end(&mut bytes)?;
    Ok(Some(bytes))
}

/// The topmost folder that has to be created before `path` can be written.
pub(super) fn first_new_dir(path: &Path) -> Option<PathBuf> {
    path.ancestors()
        .skip(1)
        .take_while(|dir| !dir.as_os_str().is_empty() && !dir.exists())
        .last()
        .map(Path::to_path_buf)
}

/// The folder of `path`, only if no part of it has become a link since it was recorded.
fn real_parent(path: &Path) -> std::io::Result<&Path> {
    let parent = path
        .parent()
        .ok_or_else(|| Error::new(ErrorKind::InvalidInput, "the path has no folder"))?;
    if std::fs::canonicalize(parent)? != parent {
        return Err(Error::new(
            ErrorKind::PermissionDenied,
            "the folder is now a link",
        ));
    }
    Ok(parent)
}

/// Writes `bytes` in one step, so that a crash leaves either the old file or the new one.
fn replace(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = real_parent(path)?;
    let name = sha256_bytes(path.as_os_str().as_encoded_bytes());
    let temporary = parent.join(format!(".lattice-undo-{}", &name[..16]));
    match std::fs::remove_file(&temporary) {
        Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let written = (|| {
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(bytes)?;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            file.set_permissions(meta.permissions())?;
        }
        file.sync_all()?;
        std::fs::rename(&temporary, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

fn remove_new_dirs(path: &Path, first: &Path) {
    for dir in path.ancestors().skip(1) {
        if !dir.starts_with(first) {
            return;
        }
        match std::fs::remove_dir(dir) {
            Err(error) if error.kind() != ErrorKind::NotFound => return,
            _ => {}
        }
    }
}

/// Makes `path` hold `bytes`, or nothing. Folders the run created go when they are empty.
pub(super) fn put(
    path: &Path,
    bytes: Option<&[u8]>,
    new_dir: Option<&Path>,
) -> std::io::Result<()> {
    match bytes {
        Some(bytes) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            replace(path, bytes)
        }
        None => {
            if path.parent().is_some_and(Path::exists) {
                real_parent(path)?;
            }
            match std::fs::remove_file(path) {
                Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
                _ => {}
            }
            if let Some(first) = new_dir {
                remove_new_dirs(path, first);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn change(before: Option<&str>, after: Option<&str>, intended: Option<&str>) -> Change {
        Change {
            before: before.map(|text| text.as_bytes().to_vec()),
            after: after.map(|text| sha256_bytes(text.as_bytes())),
            intended: intended.map(|text| text.as_bytes().to_vec()),
            ..Change::default()
        }
    }

    #[test]
    fn a_chain_of_writes_leads_back_to_the_first_text() {
        let chain = [
            change(Some("원본"), Some("하나"), None),
            change(Some("하나"), Some("둘"), None),
        ];
        let first = Origin::Reachable(Some("원본".as_bytes()));
        assert_eq!(origin(&chain, Some("둘".as_bytes())), first);
        assert_eq!(origin(&chain, Some("원본".as_bytes())), first);
        assert_eq!(
            origin(&chain, Some("내가 고침".as_bytes())),
            Origin::MovedOn
        );
        assert_eq!(origin(&chain, None), Origin::MovedOn, "a deleted file");
        assert_eq!(origin(&[], None), Origin::MovedOn);
    }

    #[test]
    fn an_edit_between_two_writes_is_not_thrown_away() {
        let chain = [
            change(Some("원본"), Some("하나"), None),
            change(Some("하나 + 내 메모"), Some("둘"), None),
        ];
        assert_eq!(origin(&chain, Some("둘".as_bytes())), Origin::MovedOn);
    }

    #[test]
    fn a_write_cut_short_is_recognised_at_any_byte() {
        let text = "새로 쓰던 긴 내용";
        let cut = [change(Some("원본"), None, Some(text))];
        for end in 0..=text.len() {
            assert_eq!(
                origin(&cut, Some(&text.as_bytes()[..end])),
                Origin::Reachable(Some("원본".as_bytes())),
                "{end}"
            );
        }
        assert_eq!(origin(&cut, Some("다른 글".as_bytes())), Origin::MovedOn);
    }

    #[test]
    fn files_and_new_folders_go_back_and_other_files_stay() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let path = root.join("보관함/9월/회의록.md");
        let new_dir = first_new_dir(&path).unwrap();
        assert_eq!(new_dir, root.join("보관함"));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "새 글").unwrap();
        assert_eq!(first_new_dir(&path), None);
        put(&path, None, Some(&new_dir)).unwrap();
        assert!(!new_dir.exists());
        assert!(root.exists());

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(root.join("보관함/내 메모.md"), "둘 것").unwrap();
        std::fs::write(&path, "새 글").unwrap();
        put(&path, None, Some(&new_dir)).unwrap();
        assert!(root.join("보관함/내 메모.md").exists());
    }

    #[cfg(unix)]
    #[test]
    fn a_link_is_never_followed_and_the_mode_is_kept() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let outside = root.join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("a.md"), "남의 글").unwrap();
        std::os::unix::fs::symlink(&outside, root.join("link")).unwrap();
        assert!(put(&root.join("link/a.md"), Some(b"x"), None).is_err());
        assert!(put(&root.join("link/a.md"), None, None).is_err());
        assert_eq!(
            std::fs::read(outside.join("a.md")).unwrap(),
            "남의 글".as_bytes()
        );
        std::os::unix::fs::symlink(outside.join("a.md"), root.join("leaf.md")).unwrap();
        assert!(held(&root.join("leaf.md")).is_err());

        let script = root.join("run.sh");
        std::fs::write(&script, "after").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o750)).unwrap();
        put(&script, Some(b"before"), None).unwrap();
        let mode = std::fs::metadata(&script).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o750);
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 4, "no leftovers");
    }
}
