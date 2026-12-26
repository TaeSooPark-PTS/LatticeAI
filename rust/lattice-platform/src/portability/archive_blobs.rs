use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Read, Seek};
use std::path::{Path, PathBuf};

use lattice_knowledge::archive_limits::MAX_ENTRY_BYTES;
use lattice_vault::files;

use super::archive_merge::ChangeCounts;
use super::bounded_io::copy_entry;
use super::graph::BLOBS_PREFIX;

pub(super) struct StagedBlobs {
    root: PathBuf,
    files: Vec<String>,
}

impl StagedBlobs {
    pub(super) fn extract<R: Read + Seek>(
        archive: &mut zip::ZipArchive<R>,
        names: &[String],
        root: PathBuf,
        dest: &Path,
    ) -> Result<Self, String> {
        fs::create_dir(&root).map_err(|err| err.to_string())?;
        let mut files = Vec::new();
        for name in names {
            let Some(relative) = name.strip_prefix(BLOBS_PREFIX) else {
                continue;
            };
            if relative.is_empty() || relative.ends_with('/') {
                continue;
            }
            let path = root.join(relative);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|err| err.to_string())?;
            }
            let file = File::options()
                .write(true)
                .create_new(true)
                .open(&path)
                .map_err(|err| err.to_string())?;
            let entry = archive.by_name(name).map_err(|err| err.to_string())?;
            let mut stored =
                files::Writer::new(&dest.join(relative), file).map_err(|err| err.to_string())?;
            copy_entry(entry, &mut stored, MAX_ENTRY_BYTES)?;
            stored.finish().map_err(|err| err.to_string())?;
            files.push(relative.to_owned());
        }
        Ok(Self { root, files })
    }

    pub(super) fn len(&self) -> usize {
        self.files.len()
    }

    pub(super) fn merge_plan(&self, dest: &Path) -> Result<(ChangeCounts, Vec<String>), String> {
        let mut counts = ChangeCounts::default();
        let mut additions = Vec::new();
        for name in &self.files {
            match compare_blob(dest, &self.root, name).map_err(|err| err.to_string())? {
                BlobMatch::Missing => additions.push(name.clone()),
                BlobMatch::Identical => counts.unchanged += 1,
                BlobMatch::Conflict => counts.conflicts.push(name.clone()),
            }
        }
        counts.additions = additions.len();
        Ok((counts, additions))
    }

    pub(super) fn apply_merge(
        &self,
        dest: &Path,
        additions: &[String],
        change: &mut BlobChange,
    ) -> Result<(), String> {
        for name in additions {
            let target = dest.join(name);
            let parent = Path::new(name).parent().unwrap_or_else(|| Path::new(""));
            let mut path = dest.to_path_buf();
            create_checked_dir(&path, &mut change.created_dirs)?;
            for part in parent.iter() {
                path.push(part);
                create_checked_dir(&path, &mut change.created_dirs)?;
            }
            fs::hard_link(self.root.join(name), &target).map_err(|err| err.to_string())?;
            change.added.push(target);
        }
        Ok(())
    }

    pub(super) fn apply_replace(
        &self,
        dest: &Path,
        previous: &Path,
        change: &mut BlobChange,
    ) -> Result<(), String> {
        match fs::symlink_metadata(dest) {
            Ok(meta) if meta.is_dir() => {
                fs::rename(dest, previous).map_err(|err| err.to_string())?;
                change.previous = Some(previous.to_path_buf());
            }
            Ok(_) => return Err("The live attachment path must be a directory.".into()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => return Err(err.to_string()),
        }
        fs::rename(&self.root, dest).map_err(|err| err.to_string())?;
        change.replaced = true;
        Ok(())
    }
}

enum BlobMatch {
    Missing,
    Identical,
    Conflict,
}

fn compare_blob(dest: &Path, staged: &Path, name: &str) -> io::Result<BlobMatch> {
    let relative = Path::new(name);
    let mut path = dest.to_path_buf();
    for part in
        std::iter::once(None).chain(relative.parent().into_iter().flat_map(Path::iter).map(Some))
    {
        if let Some(part) = part {
            path.push(part);
        }
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => return Ok(BlobMatch::Conflict),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(BlobMatch::Missing),
            Err(err) => return Err(err),
        }
    }
    let path = path.join(relative.file_name().ok_or(io::ErrorKind::InvalidInput)?);
    match fs::symlink_metadata(&path) {
        Ok(meta) if meta.is_file() => {
            if contents_match(files::open(path)?, files::open(staged.join(relative))?)? {
                Ok(BlobMatch::Identical)
            } else {
                Ok(BlobMatch::Conflict)
            }
        }
        Ok(_) => Ok(BlobMatch::Conflict),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(BlobMatch::Missing),
        Err(err) => Err(err),
    }
}

fn contents_match(left: files::Reader, right: files::Reader) -> io::Result<bool> {
    if left.size()? != right.size()? {
        return Ok(false);
    }
    let mut left = BufReader::new(left);
    let mut right = BufReader::new(right);
    loop {
        let lhs = left.fill_buf()?;
        let rhs = right.fill_buf()?;
        let len = lhs.len().min(rhs.len());
        if len == 0 {
            return Ok(lhs.is_empty() && rhs.is_empty());
        }
        if lhs[..len] != rhs[..len] {
            return Ok(false);
        }
        left.consume(len);
        right.consume(len);
    }
}

fn create_checked_dir(dir: &Path, created: &mut Vec<PathBuf>) -> Result<(), String> {
    match fs::create_dir(dir) {
        Ok(()) => created.push(dir.to_path_buf()),
        Err(err)
            if err.kind() == io::ErrorKind::AlreadyExists
                && fs::symlink_metadata(dir).is_ok_and(|meta| meta.is_dir()) => {}
        Err(err) => return Err(err.to_string()),
    }
    Ok(())
}

#[derive(Default)]
pub(super) struct BlobChange {
    previous: Option<PathBuf>,
    replaced: bool,
    added: Vec<PathBuf>,
    created_dirs: Vec<PathBuf>,
}

impl BlobChange {
    pub(super) fn rollback(self, dest: &Path) -> Result<(), String> {
        let mut errors = Vec::new();
        let mut record = |result: io::Result<()>| {
            if let Err(err) = result {
                errors.push(err.to_string());
            }
        };
        if self.replaced {
            record(fs::remove_dir_all(dest));
        }
        if let Some(previous) = self.previous {
            record(fs::rename(previous, dest));
        }
        for path in self.added {
            record(fs::remove_file(path));
        }
        for path in self.created_dirs.into_iter().rev() {
            record(fs::remove_dir(path));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join(", "))
        }
    }
}

pub(super) fn walk_blob_files(
    root: &Path,
    mut visit: impl FnMut(&Path) -> Result<(), String>,
) -> Result<usize, String> {
    match fs::symlink_metadata(root) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err("The live attachment path must be a directory.".into()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err.to_string()),
    }
    let mut dirs = vec![root.to_path_buf()];
    let mut count = 0usize;
    let mut visited = 0usize;
    while let Some(dir) = dirs.pop() {
        if !fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
            return Err("Attachment directories cannot be symlinks.".into());
        }
        for entry in fs::read_dir(dir).map_err(|err| err.to_string())? {
            visited += 1;
            if visited > lattice_knowledge::archive_limits::MAX_ENTRIES {
                return Err("Archive entry count limit exceeded.".into());
            }
            let entry = entry.map_err(|err| err.to_string())?;
            let kind = entry.file_type().map_err(|err| err.to_string())?;
            if kind.is_dir() {
                dirs.push(entry.path());
            } else if kind.is_file() {
                visit(&entry.path())?;
                count += 1;
            } else {
                return Err("Attachments must be regular files or directories.".into());
            }
        }
    }
    Ok(count)
}
