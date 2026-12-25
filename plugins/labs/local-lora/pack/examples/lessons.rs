//! Writes the files that a run in the application needs: `lessons <folder>`.

#[path = "../tests/shared/mod.rs"]
mod shared;

use std::path::PathBuf;

fn main() -> shared::Checked {
    let folder = PathBuf::from(std::env::args().nth(1).ok_or("name a folder")?);
    let (record, samples) = shared::lessons(1500, 4)?;
    std::fs::create_dir_all(&folder)?;
    let own = shared::questions("tag", "#", 40, &samples);
    std::fs::write(folder.join("own.jsonl"), own)?;
    std::fs::write(
        folder.join("general.jsonl"),
        shared::questions("copy", "", 60, ""),
    )?;
    std::fs::write(folder.join("record.json"), serde_json::to_vec(&record)?)?;
    std::fs::write(folder.join("samples.jsonl"), samples)?;
    Ok(())
}
