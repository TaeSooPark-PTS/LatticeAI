//! Seconds for each page of a PDF: `pages <file.pdf> [pages]`.

use std::io::Write;
use std::time::Instant;

use music_omr::net::Net;
use music_omr::paper::Paper;
use music_omr::piece::{read, Carry};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let given: Vec<String> = std::env::args().skip(1).collect();
    let file = given.first().ok_or("name a PDF")?;
    let paper = Paper::open(std::fs::read(file)?)?;
    let count: usize = given.get(1).map_or(Ok(paper.pages()), |own| own.parse())?;
    let net = Net::trained()?;
    let mut carry = Carry::default();
    let start = Instant::now();
    for page in 0..count.min(paper.pages()) {
        let own = Instant::now();
        let picture = paper.draw(page)?;
        let drawn = own.elapsed().as_secs_f64();
        let bars = read(&net, &picture, &mut carry).map_or(0, |sheet| sheet.bars.len());
        let seconds = own.elapsed().as_secs_f64();
        writeln!(
            std::io::stdout(),
            "page {}: {bars} bars, drawn in {drawn:.2} s, read in {seconds:.2} s",
            page + 1
        )?;
    }
    writeln!(
        std::io::stdout(),
        "all: {:.2} s",
        start.elapsed().as_secs_f64()
    )?;
    Ok(())
}
