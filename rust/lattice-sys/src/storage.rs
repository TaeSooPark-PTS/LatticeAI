use std::path::Path;

#[cfg(unix)]
pub fn storage_id(path: &Path) -> Option<String> {
    use std::os::unix::fs::MetadataExt;

    let metadata = std::fs::metadata(path).ok()?;
    Some(format!("dev:{}", metadata.dev()))
}

#[cfg(windows)]
pub fn storage_id(path: &Path) -> Option<String> {
    let absolute = std::path::absolute(path).ok()?;
    match absolute.components().next()? {
        std::path::Component::Prefix(prefix) => Some(format!(
            "volume:{}",
            prefix.as_os_str().to_string_lossy().to_ascii_uppercase()
        )),
        _ => None,
    }
}

#[cfg(not(any(unix, windows)))]
pub fn storage_id(_: &Path) -> Option<String> {
    None
}
