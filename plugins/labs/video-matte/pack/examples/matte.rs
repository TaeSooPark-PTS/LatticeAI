//! Cuts a subject out without the application: `matte cut <video> <mask> <folder> <input as JSON>`
//! or `matte measure <found video> <true video>`. It works in the current folder.

use std::error::Error;
use std::io::Write;
use std::path::Path;

use lattice_pack_sdk::testing::MemoryHost;
use lattice_pack_sdk::Content;
use serde_json::{json, Value};
use video_matte_pack::VideoMatte;

fn main() -> Result<(), Box<dyn Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = given.iter().map(String::as_str).collect();
    let host = MemoryHost::for_pack::<VideoMatte>()?;
    let video = "video/x-yuv4mpeg";
    let (action, host, input, folder) = match words[..] {
        ["cut", film, mask, folder, input] => {
            let name = Path::new(mask).file_name().unwrap_or_default();
            let host = host.file("video", film, video, &std::fs::read(film)?).file(
                "mask",
                &name.to_string_lossy(),
                "image/png",
                &std::fs::read(mask)?,
            );
            ("cut", host, serde_json::from_str::<Value>(input)?, folder)
        }
        ["measure", found, truth] => {
            let host = host
                .file("found", found, video, &std::fs::read(found)?)
                .file("truth", truth, video, &std::fs::read(truth)?);
            ("measure", host, json!({}), ".")
        }
        _ => return Err("say `cut` or `measure`, and name the files".into()),
    };
    let done = host.run::<VideoMatte>(action, input)?;
    for file in done.files {
        let place = Path::new(folder).join(&file.name);
        match file.content {
            Content::Inline(bytes) => std::fs::write(place, bytes.0)?,
            Content::File(own) => drop(std::fs::rename(own, place)?),
        }
    }
    writeln!(std::io::stdout(), "{}", done.output)?;
    Ok(())
}
