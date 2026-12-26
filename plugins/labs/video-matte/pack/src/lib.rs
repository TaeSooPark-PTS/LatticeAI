//! Lifts a subject out of a video: marked once, followed through all frames, with fine edges.

pub mod alpha;
pub mod film;
pub mod flow;
pub mod follow;
pub mod mask;
pub mod out;
pub mod plane;
pub mod score;
pub mod solve;

use std::collections::BTreeMap;
use std::ops::Range;
use std::sync::Arc;

use audio_text_edit::work::checkpoint;
use lattice_pack_sdk::{
    input, read_all, Bytes, Content, ErrorCode, Host, Outcome, OutputFile, Pack, PackError,
    PackResult, Request,
};
use serde::{Deserialize, Serialize};
use video_studio_pack::clock::Frames;
use video_studio_pack::picture::{fitted, shrink, Picture};
use video_studio_pack::video::Video;

use crate::alpha::{own_colors, Outline};
use crate::film::Film;
use crate::follow::{pick, Follower, Sight};
use crate::out::{Layer, Plain, Rate};
use crate::plane::{hands, Size};
use crate::score::Score;

const MAX_MASK_BYTES: u64 = 128 << 20;
/// Pixels of the small pictures on which the subject is followed.
const SMALL: usize = 240_000;
const MAX_NAMED: usize = 200;
/// What plain results may weigh together.
const MAX_PLAIN_BYTES: u64 = 1_020 << 20;

#[derive(Debug, Default)]
pub struct VideoMatte;

#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Edge {
    Sharp,
    #[default]
    Soft,
    Hair,
}

impl Edge {
    fn margin(self) -> usize {
        match self {
            Self::Sharp => 2,
            Self::Soft => 4,
            Self::Hair => 10,
        }
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
struct Place {
    #[serde(default)]
    frame: u64,
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

#[derive(Deserialize)]
struct PickInput {
    #[serde(flatten)]
    place: Place,
    #[serde(default)]
    edge: Edge,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Wanted {
    Matte,
    Cutout,
    Background,
}

#[derive(Deserialize)]
struct CutInput {
    #[serde(default)]
    subject: Option<Place>,
    #[serde(default)]
    first_frame: u64,
    #[serde(default)]
    end_frame: Option<u64>,
    #[serde(default)]
    edge: Edge,
    #[serde(default = "standard_results")]
    results: Vec<Wanted>,
    #[serde(default = "standard_background")]
    background: String,
}

fn standard_results() -> Vec<Wanted> {
    vec![Wanted::Matte]
}

fn standard_background() -> String {
    "#00b140".into()
}

#[derive(Serialize)]
struct Picked {
    width: usize,
    height: usize,
    /// Share of the picture that the subject fills, in thousandths.
    area: u64,
}

#[derive(Serialize)]
struct Cut {
    width: usize,
    height: usize,
    first_frame: u64,
    frames: u64,
    marked: Vec<u64>,
    /// Frames whose outline is worth a look.
    unsure: Vec<u64>,
    /// Frames in which the subject was not found. They are empty.
    lost: Vec<u64>,
}

impl Pack for VideoMatte {
    const MANIFEST: &'static str = include_str!("../pack.json");

    fn invoke(&mut self, host: &dyn Host, request: &Request) -> PackResult<Outcome> {
        match request.action.as_str() {
            "pick" => pick_subject(host, request),
            "cut" => cut(host, request),
            "measure" => measure(host, request),
            other => Err(PackError::invalid(format!("unknown action `{other}`"))),
        }
    }
}

fn small_size(size: Size) -> Size {
    let most = (SMALL as f64 * size.0 as f64 / size.1 as f64).sqrt() as usize;
    fitted(size.0, size.1, most.max(16))
}

fn small(picture: &Picture, size: Size) -> Vec<u8> {
    shrink(&picture.data, (picture.width, picture.height), size, 3)
}

/// The rectangle on the small picture.
fn area(place: &Place, size: Size, small: Size) -> PackResult<follow::Area> {
    let right = place.x.saturating_add(place.width);
    let bottom = place.y.saturating_add(place.height);
    if place.width == 0 || place.height == 0 || right > size.0 || bottom > size.1 {
        return Err(PackError::invalid(format!(
            "the rectangle does not lie inside the picture of {}x{}",
            size.0, size.1
        )));
    }
    let area = [
        place.x * small.0 / size.0,
        place.y * small.1 / size.1,
        (right * small.0).div_ceil(size.0),
        (bottom * small.1).div_ceil(size.1),
    ];
    Ok(area)
}

fn picture_at(host: &dyn Host, video: &mut Video, frame: u64) -> PackResult<Picture> {
    if frame >= video.frames.count() {
        return Err(PackError::invalid(format!(
            "the video has only {} frames",
            video.frames.count()
        ))
        .at("/frame"));
    }
    let width = video.width;
    video.picture(host, frame, width)
}

fn png(name: String, size: Size, data: &[u8], colored: bool) -> PackResult<OutputFile> {
    Ok(OutputFile {
        name,
        media_type: "image/png".into(),
        content: Content::Inline(Bytes(mask::write(size, data, colored)?)),
    })
}

fn bytes_of(shares: &[f32]) -> Vec<u8> {
    shares
        .iter()
        .map(|share| (share * 255.0).round() as u8)
        .collect()
}

fn pick_subject(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let PickInput { place, edge } = input(request)?;
    let mut video = Video::open(host, request)?;
    let size = (video.width, video.height);
    let small_size = small_size(size);
    let area = area(&place, size, small_size)?;
    let picture = picture_at(host, &mut video, place.frame)?;
    let sight = Sight::new(small_size, small(&picture, small_size));
    let soft = pick(&sight, area);
    let outline = Outline {
        size: small_size,
        soft: &soft,
        margin: edge.margin(),
    };
    let shares = outline.fine(&picture.data, size);
    let own = own_colors(&picture.data, size, &shares);
    let dim: Vec<u8> = own
        .iter()
        .zip(&picture.data)
        .enumerate()
        .map(|(at, (own, all))| {
            let share = shares[at / 3];
            (share * f32::from(*own) + (1.0 - share) * f32::from(*all) * 0.2).round() as u8
        })
        .collect();
    let filled = shares.iter().sum::<f32>() / shares.len() as f32;
    if filled == 0.0 {
        return Err(PackError::invalid(
            "nothing in the rectangle differs from what is around it",
        ));
    }
    let mut outcome = Outcome::of(&Picked {
        width: size.0,
        height: size.1,
        area: (filled * 1_000.0).round() as u64,
    })?;
    let name = format!("mask-{:06}.png", place.frame);
    outcome
        .files
        .push(png(name, size, &bytes_of(&shares), false)?);
    outcome
        .files
        .push(png("preview.png".into(), size, &dim, true)?);
    Ok(outcome)
}

fn read_color(text: &str) -> PackResult<[u8; 3]> {
    let bad = || PackError::invalid("a color looks like #00b140").at("/background");
    let digits = text
        .strip_prefix('#')
        .filter(|digits| digits.len() == 6 && digits.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(bad)?;
    let value = u32::from_str_radix(digits, 16).map_err(|_| bad())?;
    let [_, r, g, b] = value.to_be_bytes();
    Ok([r, g, b])
}

/// Reads all masks; each belongs to the frame that its name ends with.
fn marked(
    host: &dyn Host,
    request: &Request,
    range: &Range<u64>,
    size: Size,
    small_size: Size,
) -> PackResult<BTreeMap<u64, Vec<bool>>> {
    let mut all = BTreeMap::new();
    for blob in request.blobs.iter().filter(|blob| blob.slot == "mask") {
        let wrong = |text: String| Err(PackError::invalid(text).at("/inputs/mask"));
        let frame = mask::number(&blob.name).unwrap_or(range.start);
        if !range.contains(&frame) {
            return wrong(format!(
                "`{}` belongs to a frame that is not cut",
                blob.name
            ));
        }
        let (own, marks) = mask::read(&read_all(host, blob, MAX_MASK_BYTES)?)
            .map_err(|error| error.at("/inputs/mask"))?;
        if own != size {
            return wrong(format!(
                "`{}` has {}x{} pixels, the video {}x{}",
                blob.name, own.0, own.1, size.0, size.1
            ));
        }
        let marks = mask::resized(&marks, own, small_size);
        if !marks.contains(&true) {
            return wrong(format!("`{}` marks nothing", blob.name));
        }
        if all.insert(frame, marks).is_some() {
            return wrong(format!("two masks belong to frame {frame}"));
        }
    }
    Ok(all)
}

/// Frames for each second. Frames of uneven length get their mean.
fn rate(frames: &Frames, range: &Range<u64>) -> Rate {
    let count = range.end - range.start;
    let length = frames
        .pts(range.end)
        .saturating_sub(frames.pts(range.start))
        .max(1)
        .unsigned_abs();
    let over = count.saturating_mul(u64::from(frames.tick.den));
    let under = length.saturating_mul(u64::from(frames.tick.num)).max(1);
    let (mut a, mut b) = (over.max(1), under);
    while b > 0 {
        (a, b) = (b, a % b);
    }
    (over.max(1) / a, under / a)
}

/// What was found in all frames, on small pictures.
struct Followed {
    size: Size,
    soft: Film,
    unsure: Vec<u64>,
    lost: Vec<u64>,
}

struct Way<'a> {
    host: &'a dyn Host,
    pictures: Film,
    done: u64,
    total: u64,
    found: Followed,
    start: u64,
}

impl Way<'_> {
    fn sight(&mut self, frame: u64) -> PackResult<Arc<Sight>> {
        let rgb = self.pictures.get(frame - self.start)?;
        Ok(Arc::new(Sight::new(self.found.size, rgb)))
    }

    fn put(&mut self, frame: u64, soft: &[f32]) -> PackResult<()> {
        self.done += 1;
        let part = self.done * 400 / self.total;
        self.host.progress(100 + part as u32, "follow");
        self.found.soft.put(frame - self.start, &bytes_of(soft))
    }

    /// Goes through frames next to a marked one, in the order given.
    fn go(
        &mut self,
        key: &Arc<Sight>,
        marks: &[bool],
        frames: impl Iterator<Item = u64>,
    ) -> PackResult<()> {
        let mut follower = Follower::new(Arc::clone(key), marks);
        for frame in frames {
            checkpoint(self.host)?;
            let seen = follower.step(self.sight(frame)?);
            self.put(frame, &seen.soft)?;
            if seen.lost {
                self.found.lost.push(frame);
            } else if seen.unsure {
                self.found.unsure.push(frame);
            }
        }
        Ok(())
    }
}

fn follow_all(
    host: &dyn Host,
    video: &mut Video,
    range: &Range<u64>,
    marks: &mut BTreeMap<u64, Vec<bool>>,
    subject: Option<&Place>,
) -> PackResult<Followed> {
    let size = (video.width, video.height);
    let small_size = small_size(size);
    let pixels = small_size.0 * small_size.1;
    let mut pictures = Film::create(3 * pixels)?;
    let count = range.end - range.start;
    video.play(
        &|| checkpoint(host),
        range.clone(),
        small_size.0,
        |frame, picture| {
            pictures.put(frame - range.start, &small(&picture, small_size))?;
            host.progress(((frame - range.start) * 100 / count) as u32, "read");
            Ok(true)
        },
    )?;
    let mut way = Way {
        host,
        pictures,
        done: 0,
        total: count,
        start: range.start,
        found: Followed {
            size: small_size,
            soft: Film::create(pixels)?,
            unsure: Vec::new(),
            lost: Vec::new(),
        },
    };
    if let Some(place) = subject {
        let area = area(place, size, small_size)?;
        let sight = way.sight(place.frame)?;
        let found: Vec<bool> = pick(&sight, area)
            .iter()
            .map(|share| *share > 0.5)
            .collect();
        if !found.contains(&true) {
            return Err(PackError::invalid(
                "nothing in the rectangle differs from what is around it",
            )
            .at("/subject"));
        }
        marks.insert(place.frame, found);
    }
    let keys: Vec<u64> = marks.keys().copied().collect();
    for (at, (key, marks)) in marks.iter().enumerate() {
        let from = match at.checked_sub(1).map(|before| keys[before]) {
            Some(before) => (before + key) / 2 + 1,
            None => range.start,
        };
        let to = keys
            .get(at + 1)
            .map_or(range.end, |next| (key + next) / 2 + 1);
        let sight = way.sight(*key)?;
        let solid: Vec<f32> = marks.iter().map(|m| f32::from(u8::from(*m))).collect();
        way.put(*key, &solid)?;
        way.go(&sight, marks, (from..*key).rev())?;
        way.go(&sight, marks, key + 1..to)?;
    }
    let mut found = way.found;
    found.lost.sort_unstable();
    found.unsure.sort_unstable();
    Ok(found)
}

/// Places where finished frames go.
struct Results {
    size: Size,
    color: [u8; 3],
    matte: Option<Plain>,
    cutout: Option<Layer>,
    background: Option<Plain>,
}

impl Results {
    fn wants_colors(&self) -> bool {
        self.cutout.is_some() || self.background.is_some()
    }

    fn add(&mut self, shares: &[u8], own: &[u8]) -> PackResult<()> {
        if let Some(matte) = &mut self.matte {
            matte.gray(shares, self.size)?;
        }
        if let Some(cutout) = &mut self.cutout {
            cutout.frame(own, shares)?;
        }
        if let Some(background) = &mut self.background {
            let mixed: Vec<u8> = own
                .iter()
                .enumerate()
                .map(|(at, own)| {
                    let share = u32::from(shares[at / 3]);
                    let behind = u32::from(self.color[at % 3]);
                    ((share * u32::from(*own) + (255 - share) * behind + 127) / 255) as u8
                })
                .collect();
            background.color(&mixed, self.size)?;
        }
        Ok(())
    }

    fn finish(self) -> PackResult<Vec<OutputFile>> {
        let mut files = Vec::new();
        if let Some(matte) = self.matte {
            files.push(matte.finish("matte.y4m")?);
        }
        if let Some(cutout) = self.cutout {
            files.push(cutout.finish("cutout.mov")?);
        }
        if let Some(background) = self.background {
            files.push(background.finish("background.y4m")?);
        }
        Ok(files)
    }
}

/// Makes the edges of a few frames fine, each on its own thread.
fn refine(
    batch: &mut Vec<(Picture, Vec<u8>)>,
    (small_size, margin): (Size, usize),
    results: &mut Results,
) -> PackResult<()> {
    let colors = results.wants_colors();
    let done: Vec<(Vec<u8>, Vec<u8>)> = std::thread::scope(|scope| {
        let hands: Vec<_> = batch
            .iter()
            .map(|(picture, soft)| {
                scope.spawn(move || {
                    let soft: Vec<f32> = soft.iter().map(|s| f32::from(*s) / 255.0).collect();
                    let outline = Outline {
                        size: small_size,
                        soft: &soft,
                        margin,
                    };
                    let size = (picture.width, picture.height);
                    let shares = outline.fine(&picture.data, size);
                    let own = if colors {
                        own_colors(&picture.data, size, &shares)
                    } else {
                        Vec::new()
                    };
                    (bytes_of(&shares), own)
                })
            })
            .collect();
        hands
            .into_iter()
            .map(|hand| {
                hand.join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    });
    batch.clear();
    done.iter()
        .try_for_each(|(shares, own)| results.add(shares, own))
}

fn cut(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let input: CutInput = input(request)?;
    let color = read_color(&input.background)?;
    if input.results.is_empty() {
        return Err(PackError::invalid("no result is asked for").at("/results"));
    }
    let mut video = Video::open(host, request)?;
    let size = (video.width, video.height);
    let end = input.end_frame.unwrap_or(video.frames.count());
    let range = input.first_frame..end;
    if range.is_empty() || end > video.frames.count() {
        let count = video.frames.count();
        return Err(
            PackError::invalid(format!("the video has the frames 0 to {}", count - 1))
                .at("/end_frame"),
        );
    }
    let plain = [Wanted::Matte, Wanted::Background]
        .iter()
        .filter(|wanted| input.results.contains(wanted))
        .count() as u64;
    let fit = MAX_PLAIN_BYTES / (plain.max(1) * out::frame_bytes(size));
    if plain > 0 && range.end - range.start > fit {
        return Err(PackError::new(
            ErrorCode::LimitExceeded,
            format!("only {fit} frames of this size fit in one result; cut the video in parts"),
        )
        .at("/end_frame"));
    }
    let mut marks = marked(host, request, &range, size, small_size(size))?;
    if let Some(place) = &input.subject {
        if !range.contains(&place.frame) || marks.contains_key(&place.frame) {
            return Err(PackError::invalid(
                "the rectangle needs a frame that is cut and has no mask",
            )
            .at("/subject/frame"));
        }
    } else if marks.is_empty() {
        return Err(
            PackError::invalid("mark the subject with a mask or a rectangle").at("/subject"),
        );
    }
    let wants = |wanted: Wanted| input.results.contains(&wanted);
    let rate = rate(&video.frames, &range);
    let open = |wanted| wants(wanted).then(|| Plain::create(size, rate)).transpose();
    let mut results = Results {
        size,
        color,
        matte: open(Wanted::Matte)?,
        background: open(Wanted::Background)?,
        cutout: wants(Wanted::Cutout)
            .then(|| Layer::create(size, rate))
            .transpose()?,
    };
    let mut found = follow_all(host, &mut video, &range, &mut marks, input.subject.as_ref())?;
    let how = (found.size, input.edge.margin());
    let count = range.end - range.start;
    let mut batch = Vec::with_capacity(hands());
    video.play(
        &|| checkpoint(host),
        range.clone(),
        size.0,
        |frame, picture| {
            let number = frame - range.start;
            batch.push((picture, found.soft.get(number)?));
            if batch.len() == hands() {
                refine(&mut batch, how, &mut results)?;
                host.progress(500 + (number * 500 / count) as u32, "edges");
            }
            Ok(true)
        },
    )?;
    refine(&mut batch, how, &mut results)?;
    found.lost.truncate(MAX_NAMED);
    found.unsure.truncate(MAX_NAMED);
    let mut outcome = Outcome::of(&Cut {
        width: size.0,
        height: size.1,
        first_frame: range.start,
        frames: count,
        marked: marks.into_keys().collect(),
        unsure: found.unsure,
        lost: found.lost,
    })?;
    outcome.files = results.finish()?;
    Ok(outcome)
}

fn measure(host: &dyn Host, request: &Request) -> PackResult<Outcome> {
    let open = |slot: &str| {
        let field = format!("/inputs/{slot}");
        let blob = request
            .blob(slot)
            .ok_or_else(|| PackError::invalid("a video is required").at(&field))?;
        Video::of(host, blob).map_err(|error| error.at(&field))
    };
    let (mut found, mut truth) = (open("found")?, open("truth")?);
    let size = (truth.width, truth.height);
    let count = truth.frames.count();
    if (found.width, found.height, found.frames.count()) != (size.0, size.1, count) {
        return Err(PackError::invalid(format!(
            "both videos need the same size and length: {}x{} with {} frames",
            size.0, size.1, count
        ))
        .at("/inputs/found"));
    }
    let gray = |picture: &Picture| -> Vec<u8> {
        picture
            .data
            .as_chunks::<3>()
            .0
            .iter()
            .map(|rgb| rgb[1])
            .collect()
    };
    let mut film = Film::create(size.0 * size.1)?;
    let check = || checkpoint(host);
    truth.play(&check, 0..count, size.0, |frame, picture| {
        host.progress((frame * 300 / count) as u32, "read");
        film.put(frame, &gray(&picture)).map(|()| true)
    })?;
    let mut score = Score::default();
    found.play(&check, 0..count, size.0, |frame, picture| {
        host.progress(300 + (frame * 700 / count) as u32, "compare");
        score.add(gray(&picture), film.get(frame)?, size);
        Ok(true)
    })?;
    Outcome::of(&score.means())
}
