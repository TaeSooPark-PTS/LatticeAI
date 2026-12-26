//! The small language in which PipeWire talks about pictures: what each side
//! can do, and what both settled on.

const ID: u32 = 3;
const INT: u32 = 4;
const LONG: u32 = 5;
const RECTANGLE: u32 = 10;
const FRACTION: u32 = 11;
const OBJECT: u32 = 15;
const CHOICE: u32 = 19;

const FORMAT: u32 = 0x4_0003;
const BUFFERS: u32 = 0x4_0004;
const META: u32 = 0x4_0005;

pub const ENUM_FORMAT: u32 = 3;
pub const SET_FORMAT: u32 = 4;
const SET_BUFFERS: u32 = 5;
const SET_META: u32 = 6;

const MEDIA_TYPE: u32 = 1;
const MEDIA_SUBTYPE: u32 = 2;
const VIDEO_FORMAT: u32 = 0x2_0001;
const VIDEO_MODIFIER: u32 = 0x2_0002;
const VIDEO_SIZE: u32 = 0x2_0003;
const VIDEO_RATE: u32 = 0x2_0004;
const VIDEO: u32 = 2;
const RAW: u32 = 1;

const RANGE: u32 = 1;
const ENUM: u32 = 3;
const FLAGS: u32 = 4;
const MANDATORY: u32 = 8;

/// Pixels in rows without gaps between them, which can be read in place.
const LINEAR: i64 = 0;
/// The largest picture that is taken.
pub const LARGEST: u32 = 16_384;

pub const MEM_PTR: u32 = 1;
pub const MEM_FD: u32 = 2;
pub const DMA_BUF: u32 = 3;

pub const HEADER: u32 = 1;
pub const CROP: u32 = 2;
pub const CURSOR: u32 = 5;
const HEADER_BYTES: i32 = 32;
const CROP_BYTES: i32 = 16;
/// The place of the pointer without its picture.
pub const CURSOR_BYTES: i32 = 28;
const CURSOR_LARGEST: i32 = CURSOR_BYTES + 20 + 1_024 * 1_024 * 4;

/// The order of the colors in memory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colors {
    Rgb,
    Bgr,
}

const COLORS: [(u32, Colors); 4] = [
    (8, Colors::Bgr),
    (12, Colors::Bgr),
    (7, Colors::Rgb),
    (11, Colors::Rgb),
];

/// A value with its size and type in front, filled up to eight bytes.
fn pod(kind: u32, body: &[u8]) -> Vec<u8> {
    let mut pod = Vec::with_capacity(body.len() + 16);
    pod.extend((body.len() as u32).to_ne_bytes());
    pod.extend(kind.to_ne_bytes());
    pod.extend(body);
    pod.resize(pod.len().next_multiple_of(8), 0);
    pod
}

fn words(words: &[u32]) -> Vec<u8> {
    words.iter().flat_map(|word| word.to_ne_bytes()).collect()
}

/// Several values of one type. The first is the one that is liked best.
fn choice(way: u32, kind: u32, values: &[Vec<u8>]) -> Vec<u8> {
    let size = values.first().map_or(0, Vec::len) as u32;
    let mut body = words(&[way, 0, size, kind]);
    body.extend(values.concat());
    pod(CHOICE, &body)
}

fn object(kind: u32, id: u32, properties: &[(u32, u32, Vec<u8>)]) -> Vec<u8> {
    let mut body = words(&[kind, id]);
    for (key, flags, value) in properties {
        body.extend(words(&[*key, *flags]));
        body.extend(value);
    }
    pod(OBJECT, &body)
}

fn id(value: u32) -> Vec<u8> {
    pod(ID, &value.to_ne_bytes())
}

fn int(value: i32) -> Vec<u8> {
    pod(INT, &value.to_ne_bytes())
}

/// Offers to take pictures. `shared` asks for memory of the graphics card.
pub fn offer(shared: bool) -> Vec<u8> {
    let colors: Vec<Vec<u8>> = [COLORS[0].0]
        .into_iter()
        .chain(COLORS.map(|(id, _)| id))
        .map(|id| id.to_ne_bytes().to_vec())
        .collect();
    let mut properties = vec![
        (MEDIA_TYPE, 0, id(VIDEO)),
        (MEDIA_SUBTYPE, 0, id(RAW)),
        (VIDEO_FORMAT, 0, choice(ENUM, ID, &colors)),
    ];
    if shared {
        properties.push((VIDEO_MODIFIER, MANDATORY, pod(LONG, &LINEAR.to_ne_bytes())));
    }
    let sizes = [(1_280, 800), (1, 1), (LARGEST, LARGEST)].map(|(w, h)| words(&[w, h]));
    let rates = [(30, 1), (0, 1), (240, 1)].map(|(part, whole)| words(&[part, whole]));
    properties.push((VIDEO_SIZE, 0, choice(RANGE, RECTANGLE, &sizes)));
    properties.push((VIDEO_RATE, 0, choice(RANGE, FRACTION, &rates)));
    object(FORMAT, ENUM_FORMAT, &properties)
}

/// Says in what the pictures may come, and what has to come with each.
pub fn wishes(format: &Format) -> Vec<Vec<u8>> {
    let kinds = if format.shared {
        1 << DMA_BUF
    } else {
        1 << MEM_FD | 1 << MEM_PTR
    };
    let ints = |values: &[i32]| -> Vec<Vec<u8>> {
        values
            .iter()
            .map(|value| value.to_ne_bytes().to_vec())
            .collect()
    };
    let buffers = object(
        BUFFERS,
        SET_BUFFERS,
        &[
            (1, 0, choice(RANGE, INT, &ints(&[4, 3, 8]))),
            (6, 0, choice(FLAGS, INT, &ints(&[kinds]))),
        ],
    );
    let meta = |kind: u32, size: Vec<u8>| object(META, SET_META, &[(1, 0, id(kind)), (2, 0, size)]);
    let cursor = ints(&[CURSOR_LARGEST, CURSOR_BYTES, CURSOR_LARGEST]);
    vec![
        buffers,
        meta(HEADER, int(HEADER_BYTES)),
        meta(CROP, int(CROP_BYTES)),
        meta(CURSOR, choice(RANGE, INT, &cursor)),
    ]
}

/// What both sides settled on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub width: u32,
    pub height: u32,
    pub colors: Colors,
    /// Whether the pictures lie in memory of the graphics card.
    pub shared: bool,
}

fn word(bytes: &[u8], at: usize) -> Option<u32> {
    let part = bytes.get(at..at.checked_add(4)?)?;
    part.try_into().ok().map(u32::from_ne_bytes)
}

/// The first value of a pod, whether it stands alone or in a choice.
fn first(bytes: &[u8], at: usize) -> Option<(u32, &[u8])> {
    let size = word(bytes, at)? as usize;
    let kind = word(bytes, at + 4)?;
    let body = bytes.get(at + 8..(at + 8).checked_add(size)?)?;
    if kind != CHOICE {
        return Some((kind, body));
    }
    let size = word(body, 8)? as usize;
    Some((word(body, 12)?, body.get(16..16usize.checked_add(size)?)?))
}

impl Format {
    /// Reads the answer of the other side. Anything unknown is no format.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        let size = word(bytes, 0)? as usize;
        if word(bytes, 4)? != OBJECT || word(bytes, 8)? != FORMAT {
            return None;
        }
        let end = (8 + size).min(bytes.len());
        let (mut at, mut area, mut colors) = (16, None, None);
        let (mut shared, mut raw) = (false, false);
        while at + 16 <= end {
            let key = word(bytes, at)?;
            let (kind, value) = first(bytes, at + 8)?;
            match (key, kind) {
                (MEDIA_SUBTYPE, ID) => raw = word(value, 0)? == RAW,
                (VIDEO_FORMAT, ID) => {
                    let id = word(value, 0)?;
                    colors = COLORS.iter().find(|(own, _)| *own == id).map(|(_, c)| *c);
                }
                (VIDEO_MODIFIER, LONG) => shared = true,
                (VIDEO_SIZE, RECTANGLE) => area = Some((word(value, 0)?, word(value, 4)?)),
                _ => {}
            }
            let size = word(bytes, at + 8)? as usize;
            at = at.checked_add(16 + size.checked_next_multiple_of(8)?)?;
        }
        let (width, height) = area.filter(|(width, height)| {
            (1..=LARGEST).contains(width) && (1..=LARGEST).contains(height)
        })?;
        Some(Self {
            width,
            height,
            colors: colors.filter(|_| raw)?,
            shared,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settled(modifier: Option<i64>, format: u32, size: (u32, u32)) -> Vec<u8> {
        let mut properties = vec![
            (MEDIA_TYPE, 0, id(VIDEO)),
            (MEDIA_SUBTYPE, 0, id(RAW)),
            (VIDEO_FORMAT, 0, id(format)),
            (VIDEO_SIZE, 0, pod(RECTANGLE, &words(&[size.0, size.1]))),
        ];
        if let Some(modifier) = modifier {
            properties.insert(3, (VIDEO_MODIFIER, 0, pod(LONG, &modifier.to_ne_bytes())));
        }
        object(FORMAT, SET_FORMAT, &properties)
    }

    #[test]
    fn a_settled_format_is_read_back() {
        assert_eq!(
            Format::read(&settled(None, 8, (1_920, 1_080))),
            Some(Format {
                width: 1_920,
                height: 1_080,
                colors: Colors::Bgr,
                shared: false,
            })
        );
        let shared = Format::read(&settled(Some(LINEAR), 11, (10, 20))).expect("format");
        assert!(shared.shared);
        assert_eq!(shared.colors, Colors::Rgb);
    }

    #[test]
    fn an_offer_is_read_by_what_it_likes_best() {
        let offered = Format::read(&offer(false)).expect("format");
        assert_eq!((offered.width, offered.height), (1_280, 800));
        assert!(!offered.shared);
        assert!(Format::read(&offer(true)).expect("format").shared);
    }

    #[test]
    fn what_is_unknown_too_large_or_cut_off_is_no_format() {
        assert_eq!(Format::read(&settled(None, 23, (10, 10))), None);
        assert_eq!(Format::read(&settled(None, 8, (0, 10))), None);
        assert_eq!(Format::read(&settled(None, 8, (LARGEST + 1, 10))), None);
        let whole = settled(None, 8, (10, 10));
        for length in 0..whole.len() - 8 {
            assert_eq!(Format::read(&whole[..length]), None, "{length}");
        }
        let mut endless = whole;
        endless[24..28].copy_from_slice(&u32::MAX.to_ne_bytes());
        assert_eq!(Format::read(&endless), None);
    }

    #[test]
    fn every_pod_fills_whole_steps_of_eight_bytes() {
        let format = Format::read(&offer(true)).expect("format");
        for pod in [offer(true), offer(false)]
            .into_iter()
            .chain(wishes(&format))
        {
            assert_eq!(pod.len() % 8, 0);
            assert_eq!(word(&pod, 0), Some(pod.len() as u32 - 8));
        }
    }
}
