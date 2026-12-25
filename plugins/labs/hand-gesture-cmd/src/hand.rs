use std::collections::VecDeque;

use crate::Picture;

/// Smaller areas are noise. One part in so many of the picture.
const SMALLEST_PART: usize = 60;
/// The circle on which fingers are counted, as a multiple of the palm's radius.
const REACH: f32 = 1.75;
/// An arc of skin wider than so many palm radii is the wrist or a face, not a finger.
const WIDEST_FINGER: f32 = 1.0;
const STEPS: usize = 180;

/// A patch of skin that may be a hand. Places are shares of the picture, 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hand {
    pub x: f32,
    pub y: f32,
    /// Radius of the widest circle inside, as a share of the picture's height.
    pub palm: f32,
    pub fingers: usize,
}

impl Hand {
    pub fn is_open(&self) -> bool {
        (3..=5).contains(&self.fingers)
    }
}

/// Skin of any tone lies in a narrow band of colour, apart from how bright it is.
fn is_skin(red: u8, green: u8, blue: u8) -> bool {
    let (r, g, b) = (f32::from(red), f32::from(green), f32::from(blue));
    let bright = 0.299 * r + 0.587 * g + 0.114 * b;
    let cb = 128.0 - 0.168_736 * r - 0.331_264 * g + 0.5 * b;
    let cr = 128.0 + 0.5 * r - 0.418_688 * g - 0.081_312 * b;
    bright > 40.0 && (77.0..=127.0).contains(&cb) && (133.0..=173.0).contains(&cr)
}

fn neighbours(at: usize, width: usize, height: usize) -> impl Iterator<Item = usize> {
    let (x, y) = (at % width, at / width);
    [
        (x > 0).then(|| at - 1),
        (x + 1 < width).then(|| at + 1),
        (y > 0).then(|| at - width),
        (y + 1 < height).then(|| at + width),
    ]
    .into_iter()
    .flatten()
}

/// The widest circle inside a patch: its centre and radius in pixels.
fn palm(inside: &[bool], patch: &[usize], width: usize, height: usize) -> (usize, f32) {
    let mut far = vec![f32::INFINITY; inside.len()];
    let edge = |at: usize| {
        let (x, y) = (at % width, at / width);
        x == 0 || y == 0 || x + 1 == width || y + 1 == height
    };
    for &at in patch {
        if edge(at) {
            far[at] = 1.0;
        }
    }
    let reach = |far: &[f32], at: usize, dx: i64, dy: i64| -> f32 {
        let (x, y) = ((at % width) as i64 + dx, (at / width) as i64 + dy);
        if x < 0 || y < 0 || x >= width as i64 || y >= height as i64 {
            return 1.0;
        }
        let other = y as usize * width + x as usize;
        let step = if dx != 0 && dy != 0 {
            std::f32::consts::SQRT_2
        } else {
            1.0
        };
        if inside[other] {
            far[other] + step
        } else {
            step
        }
    };
    let ahead = [(-1, 0), (-1, -1), (0, -1), (1, -1)];
    for at in 0..inside.len() {
        if inside[at] {
            for (dx, dy) in ahead {
                far[at] = far[at].min(reach(&far, at, dx, dy));
            }
        }
    }
    for at in (0..inside.len()).rev() {
        if inside[at] {
            for (dx, dy) in ahead {
                far[at] = far[at].min(reach(&far, at, -dx, -dy));
            }
        }
    }
    patch.iter().fold((patch[0], 0.0), |best, &at| {
        if far[at] > best.1 {
            (at, far[at])
        } else {
            best
        }
    })
}

/// Counts the narrow arcs of a patch on a circle around the palm.
fn fingers(inside: &[bool], centre: (f32, f32), radius: f32, width: usize, height: usize) -> usize {
    let ring: Vec<bool> = (0..STEPS)
        .map(|step| {
            let angle = std::f32::consts::TAU * step as f32 / STEPS as f32;
            let x = (centre.0 + REACH * radius * angle.cos()).round();
            let y = (centre.1 + REACH * radius * angle.sin()).round();
            x >= 0.0
                && y >= 0.0
                && x < width as f32
                && y < height as f32
                && inside[y as usize * width + x as usize]
        })
        .collect();
    let Some(gap) = ring.iter().position(|skin| !skin) else {
        return 0;
    };
    let widest = (WIDEST_FINGER / REACH / std::f32::consts::TAU * STEPS as f32).round() as usize;
    let (mut count, mut arc) = (0, 0);
    for step in 1..=STEPS {
        if ring[(gap + step) % STEPS] {
            arc += 1;
        } else {
            count += usize::from(arc > 1 && arc <= widest);
            arc = 0;
        }
    }
    count
}

/// All patches of skin that are large enough, the largest first.
pub fn hands(picture: &Picture) -> Vec<Hand> {
    let (width, height) = (picture.width, picture.height);
    let skin: Vec<bool> = picture
        .rgb
        .as_chunks::<3>()
        .0
        .iter()
        .map(|[red, green, blue]| is_skin(*red, *green, *blue))
        .collect();
    let mut taken = vec![false; skin.len()];
    let mut found = Vec::new();
    for start in 0..skin.len() {
        if !skin[start] || taken[start] {
            continue;
        }
        taken[start] = true;
        let mut patch = Vec::new();
        let mut waiting = VecDeque::from([start]);
        while let Some(at) = waiting.pop_front() {
            patch.push(at);
            for next in neighbours(at, width, height) {
                if skin[next] && !taken[next] {
                    taken[next] = true;
                    waiting.push_back(next);
                }
            }
        }
        if patch.len() * SMALLEST_PART < skin.len() {
            continue;
        }
        let mut inside = vec![false; skin.len()];
        for &at in &patch {
            inside[at] = true;
        }
        let (at, radius) = palm(&inside, &patch, width, height);
        let centre = ((at % width) as f32, (at / width) as f32);
        found.push((
            patch.len(),
            Hand {
                x: centre.0 / width as f32,
                y: centre.1 / height as f32,
                palm: radius / height as f32,
                fingers: fingers(&inside, centre, radius, width, height),
            },
        ));
    }
    found.sort_by_key(|(size, _)| std::cmp::Reverse(*size));
    found.into_iter().map(|(_, hand)| hand).collect()
}
