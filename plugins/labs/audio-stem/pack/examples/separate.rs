//! Takes a song apart without the application: `separate <song> <folder for the parts> <model>...`.
//! It works in the current folder.

use std::error::Error;
use std::io::Write;
use std::path::Path;

use audio_stem_pack::AudioStem;
use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::Content;
use serde_json::json;

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let [song, folder, models @ ..] = &given[..] else {
        return Err("name a song, a folder and the models".into());
    };
    let mut host = MemoryHost::for_pack::<AudioStem>()?;
    host = host.file("song", "song.wav", "audio/wav", &std::fs::read(song)?);
    for model in models {
        let name = Path::new(model).file_name().unwrap_or_default();
        let bytes = std::fs::read(model)?;
        host = host.file(
            "model",
            &name.to_string_lossy(),
            "application/octet-stream",
            &bytes,
        );
    }
    let done = host.run::<AudioStem>("separate", json!({}))?;
    for file in done.files {
        let place = Path::new(folder).join(&file.name);
        match file.content {
            Content::Inline(bytes) => std::fs::write(place, bytes.0)?,
            Content::File(own) => drop(std::fs::rename(own, place)?),
        }
    }
    writeln!(std::io::stdout(), "{:#}", done.output)?;
    Ok(())
}
