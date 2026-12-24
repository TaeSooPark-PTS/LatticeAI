use crate::{Error, Result};
use std::path::Path;
pub fn save(path: &Path, value: &impl serde::Serialize) -> Result<()> {
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut f = tempfile::NamedTempFile::new_in(parent).map_err(|_| Error::Denied)?;
    serde_json::to_writer(&mut f, value).map_err(|_| Error::Invalid)?;
    f.as_file().sync_all().map_err(|_| Error::Denied)?;
    f.persist(path).map_err(|_| Error::Denied)?;
    #[cfg(unix)]
    std::fs::File::open(parent)
        .and_then(|f| f.sync_all())
        .map_err(|_| Error::Denied)?;
    Ok(())
}
pub fn load<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    serde_json::from_reader(std::fs::File::open(path).map_err(|_| Error::Denied)?)
        .map_err(|_| Error::Invalid)
}
pub fn update<T: serde::Serialize + serde::de::DeserializeOwned + Default, R>(
    path: &Path,
    change: impl FnOnce(&mut T) -> Result<R>,
) -> Result<R> {
    locked(path, |data| {
        let out = change(data)?;
        save(path, data)?;
        Ok(out)
    })
}
pub fn locked<T: serde::de::DeserializeOwned + Default, R>(
    path: &Path,
    change: impl FnOnce(&mut T) -> Result<R>,
) -> Result<R> {
    let mut lock = path.as_os_str().to_owned();
    lock.push(".lock");
    let guard = std::fs::File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(lock)
        .map_err(|_| Error::Denied)?;
    guard.lock().map_err(|_| Error::Denied)?;
    let mut data = if path.try_exists().map_err(|_| Error::Denied)? {
        load(path)?
    } else {
        T::default()
    };
    change(&mut data)
}
