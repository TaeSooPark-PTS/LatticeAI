//! Reads every picture of a folder and writes what was heard beside it: `bench <folder>`.
//! Each line of `<picture>.notes` has a start in ticks, a pitch and a staff.

use std::error::Error;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use music_omr::net::Net;
use music_omr::page::Picture;
use music_omr::piece::{self, Carry};
use music_omr::score::Score;

fn heard(net: &Net, path: &Path) -> Result<String, Box<dyn Error>> {
    let mut carry = Carry::default();
    let sheet = piece::read(net, &Picture::open(&std::fs::read(path)?)?, &mut carry)?;
    let mut text = String::new();
    for sound in Score::page(&sheet, carry).sounds().0 {
        writeln!(text, "{} {} {}", sound.start, sound.key, sound.staff)?;
    }
    Ok(text)
}

fn main() -> Result<(), Box<dyn Error>> {
    let folder = std::env::args().nth(1).ok_or("name a folder")?;
    let mut pictures: Vec<PathBuf> = std::fs::read_dir(folder)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|kind| kind == "png"))
        .collect();
    pictures.sort();
    let net = Net::trained()?;
    let next = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(1, usize::from) {
            scope.spawn(|| {
                while let Some(path) = pictures.get(next.fetch_add(1, Ordering::Relaxed)) {
                    // WHY: a picture that cannot be read counts as one where nothing was heard.
                    let text = heard(&net, path).unwrap_or_default();
                    let _ = std::fs::write(path.with_extension("notes"), text);
                }
            });
        }
    });
    Ok(())
}
