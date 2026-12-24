use std::collections::HashMap;
use std::io::{Cursor, Write};

use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

use super::super::ParseError;

/// Writes a package with new contents for some entries. All others are copied as they are
/// stored, in the same order.
pub(super) fn package(bytes: &[u8], parts: &HashMap<&str, &[u8]>) -> Result<Vec<u8>, ParseError> {
    let mut archive = ZipArchive::new(Cursor::new(bytes))?;
    let mut writer = ZipWriter::new(Cursor::new(Vec::with_capacity(bytes.len())));
    writer.set_raw_comment(archive.comment().into())?;
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        let name = entry.name()?.to_string();
        let Some(content) = parts.get(name.as_str()) else {
            writer.raw_copy_file(entry)?;
            continue;
        };
        let mut options = SimpleFileOptions::default().compression_method(entry.compression());
        if let Some(time) = entry.last_modified() {
            options = options.last_modified_time(time);
        }
        if let Some(mode) = entry.unix_mode() {
            options = options.unix_permissions(mode);
        }
        drop(entry);
        writer.start_file(name.as_str(), options)?;
        writer
            .write_all(content)
            .map_err(|_| ParseError::Part(name))?;
    }
    Ok(writer.finish()?.into_inner())
}
