//! Reads pages of printed music, keeps them, plays them back and writes MusicXML.

#[cfg(test)]
mod tests;

use std::borrow::Cow;

use lattice_pack_sdk::{
    input, read_all, Bytes, ErrorCode, Host, Outcome, Pack, PackError, PackResult, Request, StoreOp,
};
use music_omr::events::QUARTER;
use music_omr::net::Net;
use music_omr::page::Picture;
use music_omr::paper::Paper;
use music_omr::score::{Score, Verdict};
use music_omr::{piece, xml, Problem};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

const MOST_PICTURE: u64 = 64 * 1024 * 1024;
const MOST_PAGES: usize = 200;
/// Bytes in one entry of the store.
const PIECE: usize = 2 * 1024 * 1024;
/// Width of the pictures for the screen.
const WIDEST: usize = 1_400;
const SCANNED: u32 = 200;
/// Heads that the network was less sure about are marked on the screen.
const UNSURE: f32 = 0.6;

/// The pack.
#[derive(Debug, Default)]
pub struct MusicOmr;

#[derive(Deserialize)]
struct ReadInput {
    /// The piece that the page belongs to.
    id: Option<String>,
    title: Option<String>,
    /// The first page of a PDF that is read; 1 when it is left out.
    first: Option<usize>,
    /// How many pages of a PDF are read; 1 when it is left out.
    count: Option<usize>,
}

#[derive(Deserialize)]
struct PieceInput {
    id: String,
}

#[derive(Deserialize)]
struct PageInput {
    id: String,
    page: usize,
}

/// What the store keeps about a piece of music.
#[derive(Serialize, Deserialize)]
struct Kept {
    title: String,
    pages: Vec<KeptPage>,
}

/// Entries of the store that hold a page.
#[derive(Clone, Serialize, Deserialize)]
struct KeptPage {
    music: usize,
    picture: usize,
}

fn piece_key(id: &str) -> String {
    format!("piece/{id}")
}

fn part_key(id: &str, page: usize, sort: &str, part: usize) -> String {
    format!("page/{id}/{page:03}/{sort}/{part:03}")
}

fn unfit(problem: &Problem) -> PackError {
    PackError::invalid(problem.to_string())
}

fn broken(error: &serde_json::Error) -> PackError {
    PackError::internal(error.to_string())
}

fn known(host: &dyn Host, id: &str) -> PackResult<Kept> {
    let entry = host.store_get(&piece_key(id))?.ok_or_else(|| {
        PackError::new(ErrorCode::NotFound, "there is no music with this id").at("/id")
    })?;
    serde_json::from_slice(&entry.value.0).map_err(|error| broken(&error))
}

fn all(host: &dyn Host) -> PackResult<Vec<(String, Kept)>> {
    let mut pieces = Vec::new();
    let mut after: Option<String> = None;
    loop {
        let entries = host.store_scan("piece/", after.as_deref(), SCANNED)?;
        let Some(last) = entries.last() else {
            return Ok(pieces);
        };
        after = Some(last.key.clone());
        for entry in entries {
            let kept = serde_json::from_slice(&entry.value.0).map_err(|error| broken(&error))?;
            pieces.push((entry.key.trim_start_matches("piece/").to_owned(), kept));
        }
    }
}

fn put(host: &dyn Host, key: String, value: Vec<u8>) -> PackResult<()> {
    let value = Bytes(value);
    host.store_apply(&[StoreOp::Put {
        key,
        value,
        expected: None,
    }])
    .map(|_| ())
}

/// Keeps bytes in as many entries as they need, and says how many.
fn put_all(host: &dyn Host, key: impl Fn(usize) -> String, bytes: &[u8]) -> PackResult<usize> {
    for (part, own) in bytes.chunks(PIECE).enumerate() {
        put(host, key(part), own.to_vec())?;
    }
    Ok(bytes.len().div_ceil(PIECE))
}

fn get_all(host: &dyn Host, key: impl Fn(usize) -> String, parts: usize) -> PackResult<Vec<u8>> {
    let mut bytes = Vec::new();
    for part in 0..parts {
        let entry = host
            .store_get(&key(part))?
            .ok_or_else(|| PackError::internal("a part of a page is missing"))?;
        bytes.extend(entry.value.0);
    }
    Ok(bytes)
}

fn music(host: &dyn Host, id: &str, page: usize, kept: &KeptPage) -> PackResult<Score> {
    let bytes = get_all(host, |part| part_key(id, page, "music", part), kept.music)?;
    serde_json::from_slice(&bytes).map_err(|error| broken(&error))
}

fn whole(host: &dyn Host, id: &str, kept: &Kept) -> PackResult<Score> {
    let mut score = Score::default();
    for (page, own) in kept.pages.iter().enumerate() {
        score.add(music(host, id, page, own)?);
    }
    Ok(score)
}

fn doubts(score: &Score, verdicts: &[Verdict]) -> Vec<Value> {
    let bars = score.measures.iter().zip(verdicts).enumerate();
    bars.filter(|(_, (_, verdict))| !verdict.doubts.is_empty())
        .map(|(index, (bar, verdict))| {
            json!({
                "bar": index,
                "number": verdict.number,
                "page": bar.page,
                "reasons": verdict.doubts,
                "beats": bar.length as f64 / QUARTER as f64,
                "expected": bar.expected() as f64 / QUARTER as f64,
            })
        })
        .collect()
}

fn told(id: &str, kept: &Kept, score: &Score) -> Value {
    let verdicts = score.verdicts();
    json!({
        "id": id,
        "title": kept.title,
        "pages": score.pages.len(),
        "staves": score.staves,
        "bars": score.measures.len(),
        "notes": score.notes(),
        "doubts": doubts(score, &verdicts),
    })
}

/// The next id for a piece.
fn fresh(host: &dyn Host) -> PackResult<String> {
    let mut largest = 0;
    for (id, _) in all(host)? {
        let number = id.strip_prefix("piece-").and_then(|own| own.parse().ok());
        largest = largest.max(number.unwrap_or(0));
    }
    Ok(format!("piece-{}", largest + 1_u32))
}

/// A file that holds pages: a picture is one page, a PDF has many.
enum Source {
    Picture(Picture),
    Paper(Paper),
}

impl Source {
    fn open(bytes: Vec<u8>) -> Result<Self, Problem> {
        if Paper::is(&bytes) {
            Paper::open(bytes).map(Self::Paper)
        } else {
            Picture::open(&bytes).map(Self::Picture)
        }
    }

    fn pages(&self) -> usize {
        match self {
            Self::Picture(_) => 1,
            Self::Paper(paper) => paper.pages(),
        }
    }

    fn page(&self, page: usize) -> Result<Cow<'_, Picture>, Problem> {
        match self {
            Self::Picture(picture) => Ok(Cow::Borrowed(picture)),
            Self::Paper(paper) => paper.draw(page).map(Cow::Owned),
        }
    }
}

/// Reads a page, keeps it behind the others and adds it to the music. Says no when it holds none.
fn add(
    host: &dyn Host,
    net: &Net,
    picture: &Picture,
    (id, kept, score): (&str, &mut Kept, &mut Score),
) -> PackResult<bool> {
    let mut carry = score.carry.clone();
    let sheet = match piece::read(net, picture, &mut carry) {
        Ok(sheet) if !sheet.bars.is_empty() => sheet,
        Ok(_) | Err(Problem::NoMusic(_)) => return Ok(false),
        Err(problem) => return Err(unfit(&problem)),
    };
    let page = kept.pages.len();
    if page >= MOST_PAGES {
        let error = format!("a piece may have at most {MOST_PAGES} pages");
        return Err(PackError::invalid(error).at("/id"));
    }
    let own = Score::page(&sheet, carry);
    let small = picture.small(WIDEST).map_err(|problem| unfit(&problem))?;
    let text = serde_json::to_vec(&own).map_err(|error| broken(&error))?;
    kept.pages.push(KeptPage {
        music: put_all(host, |part| part_key(id, page, "music", part), &text)?,
        picture: put_all(host, |part| part_key(id, page, "picture", part), &small)?,
    });
    score.add(own);
    Ok(true)
}

fn read(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let wanted: ReadInput = input(request)?;
    let blob = request
        .blob("page")
        .ok_or_else(|| PackError::invalid("choose a picture of a page or a PDF"))?;
    let earlier = wanted.id.as_deref().map(|id| known(host, id)).transpose()?;
    let stem = blob.name.rsplit_once('.').map_or(&*blob.name, |own| own.0);
    let mut kept = earlier.unwrap_or_else(|| Kept {
        title: stem.to_owned(),
        pages: Vec::new(),
    });
    if let Some(title) = wanted.title {
        kept.title = title;
    }
    let id = match wanted.id {
        Some(id) => id,
        None => fresh(host)?,
    };
    let mut score = whole(host, &id, &kept)?;
    let source =
        Source::open(read_all(host, blob, MOST_PICTURE)?).map_err(|problem| unfit(&problem))?;
    let first = wanted.first.unwrap_or(1);
    if first == 0 || first > source.pages() {
        let error = format!("the file has {} pages", source.pages());
        return Err(PackError::invalid(error).at("/first"));
    }
    let last = source.pages().min(first - 1 + wanted.count.unwrap_or(1));
    let net = Net::trained().map_err(|problem| unfit(&problem))?;
    let mut empty = Vec::new();
    for (at, page) in (first..=last).enumerate() {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        let done = at * 1000 / (last - first + 1);
        host.progress(done as u32, &format!("page {page} of {last}"));
        let picture = source.page(page - 1).map_err(|problem| unfit(&problem))?;
        if !add(host, &net, &picture, (&id, &mut kept, &mut score))? {
            empty.push(page);
        }
    }
    if empty.len() > last - first {
        return Err(PackError::invalid("there are no notes on the page"));
    }
    let mut told = told(&id, &kept, &score);
    told["file"] = json!({ "pages": source.pages(), "last": last, "empty": empty });
    put(
        host,
        piece_key(&id),
        serde_json::to_vec(&kept).map_err(|error| broken(&error))?,
    )?;
    Ok(Outcome::json(told))
}

fn list(host: &dyn Host) -> PackResult<Outcome> {
    let pieces: Vec<Value> = all(host)?
        .iter()
        .map(|(id, kept)| json!({ "id": id, "title": kept.title, "pages": kept.pages.len() }))
        .collect();
    Ok(Outcome::json(json!({ "pieces": pieces })))
}

fn open(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let PieceInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let score = whole(host, &id, &kept)?;
    Ok(Outcome::json(told(&id, &kept, &score)))
}

/// A page for the screen: its picture, and the head of every note that was read.
fn show(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let PageInput { id, page } = input(request)?;
    let kept = known(host, &id)?;
    let own = kept.pages.get(page).ok_or_else(|| {
        PackError::new(ErrorCode::NotFound, "the piece has no such page").at("/page")
    })?;
    let score = music(host, &id, page, own)?;
    let picture = get_all(
        host,
        |part| part_key(&id, page, "picture", part),
        own.picture,
    )?;
    let mut heads = Vec::new();
    for item in score
        .measures
        .iter()
        .flat_map(|bar| &bar.staves)
        .flatten()
        .flatten()
    {
        let graces = item.graces.iter().flat_map(|(_, notes)| notes);
        for tone in item.notes.iter().chain(graces) {
            heads.push(json!([
                tone.at[0].round(),
                tone.at[1].round(),
                tone.midi(),
                u8::from(tone.sure < UNSURE)
            ]));
        }
    }
    Ok(Outcome::json(json!({
        "size": score.pages.first(),
        "picture": Bytes(picture),
        "heads": heads,
    })))
}

/// Everything that sounds, in quarters, and the bars in the order in which they are played.
fn hear(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let PieceInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let score = whole(host, &id, &kept)?;
    let (sounds, played) = score.sounds();
    let quarters = |ticks: i64| (ticks as f64 / QUARTER as f64 * 1e4).round() / 1e4;
    let sounds: Vec<Value> = sounds
        .iter()
        .map(|own| {
            let (start, long) = (quarters(own.start), quarters(own.long));
            let [x, y] = own.at.map(f32::round);
            json!([start, long, own.key, own.staff, own.bar, x, y])
        })
        .collect();
    let played: Vec<Value> = played
        .iter()
        .map(|(bar, start)| {
            json!([
                bar,
                quarters(*start),
                quarters(score.measures[*bar].lasts())
            ])
        })
        .collect();
    let verdicts = score.verdicts();
    let bars = score.measures.iter().zip(&verdicts);
    let bars: Vec<Value> = bars
        .map(|(bar, verdict)| {
            json!({
                "number": verdict.number,
                "page": bar.page,
                "place": bar.place.map(f32::round),
            })
        })
        .collect();
    Ok(Outcome::json(
        json!({ "sounds": sounds, "played": played, "bars": bars }),
    ))
}

/// A name that every system takes for a file.
fn file_name(title: &str) -> String {
    let fits = |letter: char| letter.is_alphanumeric() || " -_.".contains(letter);
    let own: String = title.chars().filter(|own| fits(*own)).take(60).collect();
    let own = own.trim_matches([' ', '.']);
    format!("{}.musicxml", if own.is_empty() { "music" } else { own })
}

fn export(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let PieceInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let score = whole(host, &id, &kept)?;
    let text = xml::write(&score, &score.verdicts(), &kept.title);
    Ok(Outcome::json(told(&id, &kept, &score)).with_file(
        &file_name(&kept.title),
        "application/vnd.recordare.musicxml+xml",
        text.into_bytes(),
    ))
}

fn forget(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let PieceInput { id } = input(request)?;
    let kept = known(host, &id)?;
    let mut gone = vec![piece_key(&id)];
    for (page, own) in kept.pages.iter().enumerate() {
        gone.extend((0..own.music).map(|part| part_key(&id, page, "music", part)));
        gone.extend((0..own.picture).map(|part| part_key(&id, page, "picture", part)));
    }
    let gone: Vec<StoreOp> = gone
        .into_iter()
        .map(|key| StoreOp::Delete {
            key,
            expected: None,
        })
        .collect();
    host.store_apply(&gone)?;
    Ok(Outcome::json(json!({ "forgotten": id })))
}

impl Pack for MusicOmr {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "read" => read(host, request),
            "list" => list(host),
            "open" => open(host, request),
            "show" => show(host, request),
            "hear" => hear(host, request),
            "export" => export(host, request),
            "forget" => forget(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}
