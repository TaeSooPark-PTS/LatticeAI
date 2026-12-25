//! Finds the staves of a level page and cuts each of them into a straight strip.

use crate::page::{Page, SPACE};

/// Pixels of a page that are looked at together.
const STRIP: usize = 40;
/// Height of the straight picture of a staff, and the row of its top line.
pub const HIGH: usize = 192;
pub const TOP: f32 = 74.5;
const SIZES: [f32; 7] = [0.76, 0.84, 0.92, 1.0, 1.08, 1.17, 1.27];
/// How far a staff may bend away from a level line, in pixels.
const BEND: i32 = 14;

/// Five lines with music on them.
#[derive(Debug, Clone, PartialEq)]
pub struct Staff {
    /// Size of the staff against the common size of the page.
    pub size: f32,
    pub left: f32,
    pub right: f32,
    /// Height of the top line in the middle of each strip of the page.
    pub line: Vec<f32>,
}

impl Staff {
    /// Height of the top line at a place.
    pub fn top(&self, x: f32) -> f32 {
        let place = (x / STRIP as f32 - 0.5).clamp(0.0, (self.line.len() - 1) as f32);
        let (left, part) = (place as usize, place.fract());
        let right = (left + 1).min(self.line.len() - 1);
        self.line[left] * (1.0 - part) + self.line[right] * part
    }

    pub fn space(&self) -> f32 {
        SPACE * self.size
    }

    pub fn bottom(&self, x: f32) -> f32 {
        self.top(x) + 4.0 * self.space()
    }

    /// Where the straight picture starts on the page.
    pub fn start(&self) -> f32 {
        self.left - 1.5 * self.space()
    }

    /// A place of the straight picture on the page.
    pub fn place(&self, x: f32, y: f32) -> (f32, f32) {
        let x = self.start() + x * self.size;
        (x, self.top(x) + (y - TOP) * self.size)
    }

    /// The staff and what is around it, with level lines that are ten pixels apart.
    pub fn straight(&self, page: &Page) -> Page {
        let wide = ((self.right - self.start()) / self.size + 1.5 * SPACE).ceil() as usize;
        let wide = wide.div_ceil(8) * 8;
        let mut strip = Page::empty(wide, HIGH);
        for x in 0..wide {
            for y in 0..HIGH {
                let (from_x, from_y) = self.place(x as f32, y as f32);
                strip.ink[y * wide + x] = page.at(from_x, from_y);
            }
        }
        strip
    }
}

/// How much each row of each strip looks like the top line of a staff.
struct Looks {
    strips: usize,
    high: usize,
    like: Vec<f32>,
}

impl Looks {
    fn new(rows: &[Vec<f32>], size: f32) -> Self {
        let high = rows.first().map_or(0, Vec::len);
        let space = SPACE * size;
        let mut like = vec![0.0; rows.len() * high];
        let reach = (4.0 * space).ceil() as usize + 2;
        for (strip, row) in rows.iter().enumerate() {
            let at = |y: f32| {
                let (top, part) = (y.floor(), y.fract());
                let get = |y: f32| row.get(y as usize).copied().unwrap_or(0.0);
                get(top) * (1.0 - part) + get(top + 1.0) * part
            };
            for y in 0..high.saturating_sub(reach) {
                let mut lines = [0.0; 5];
                for (index, line) in lines.iter_mut().enumerate() {
                    *line = at(y as f32 + index as f32 * space);
                }
                let gaps: f32 = (0..4)
                    .map(|index| at(y as f32 + (index as f32 + 0.5) * space))
                    .sum::<f32>()
                    / 4.0;
                let weakest = lines.iter().copied().fold(1.0, f32::min);
                let mean = lines.iter().sum::<f32>() / 5.0;
                like[strip * high + y] = (0.5 * (mean + weakest) - gaps).max(0.0);
            }
        }
        Self {
            strips: rows.len(),
            high,
            like,
        }
    }

    fn get(&self, strip: usize, y: i32) -> f32 {
        match usize::try_from(y) {
            Ok(y) if y < self.high => self.like[strip * self.high + y],
            _ => 0.0,
        }
    }

    fn sum(&self, y: i32) -> f32 {
        (0..self.strips)
            .map(|strip| {
                (-3..=3)
                    .map(|by| self.get(strip, y + by))
                    .fold(0.0, f32::max)
            })
            .sum()
    }

    /// Follows a staff from strip to strip.
    fn follow(&self, middle: i32) -> Vec<f32> {
        let count = (2 * BEND + 1) as usize;
        let mut best = vec![vec![0.0_f32; count]; self.strips];
        let mut from = vec![vec![0_usize; count]; self.strips];
        for strip in 0..self.strips {
            for at in 0..count {
                let own = self.get(strip, middle - BEND + at as i32);
                let mut before = (0.0, at);
                if strip > 0 {
                    before = (f32::MIN, at);
                    let near = best[strip - 1].iter().enumerate();
                    for (back, value) in near.take(at + 4).skip(at.saturating_sub(3)) {
                        let away = back.abs_diff(at) as f32;
                        let value = value - 0.05 * away * away;
                        if value > before.0 {
                            before = (value, back);
                        }
                    }
                }
                best[strip][at] = own + before.0;
                from[strip][at] = before.1;
            }
        }
        let mut line = vec![0.0; self.strips];
        let Some(last) = best.last() else {
            return line;
        };
        let mut at = (0..count)
            .max_by(|a, b| last[*a].total_cmp(&last[*b]))
            .unwrap_or(0);
        for strip in (0..self.strips).rev() {
            let y = middle - BEND + at as i32;
            let (above, own, below) = (
                self.get(strip, y - 1),
                self.get(strip, y),
                self.get(strip, y + 1),
            );
            let whole = above + own + below;
            let shift = if own > 0.1 && whole > 0.0 {
                (below - above) / whole
            } else {
                0.0
            };
            line[strip] = y as f32 + shift;
            at = from[strip][at];
        }
        line
    }
}

/// Finds the staves of a page from top to bottom.
pub fn find(page: &Page) -> Vec<Staff> {
    let strips = (page.wide / STRIP).max(1);
    let rows: Vec<Vec<f32>> = (0..strips)
        .map(|strip| {
            let (from, to) = (strip * STRIP, ((strip + 1) * STRIP).min(page.wide));
            (0..page.high)
                .map(|y| {
                    let line = &page.ink[y * page.wide + from..y * page.wide + to];
                    line.iter().sum::<f32>() / (to - from) as f32
                })
                .collect()
        })
        .collect();
    let looks: Vec<Looks> = SIZES.iter().map(|size| Looks::new(&rows, *size)).collect();
    let mut found: Vec<(f32, i32, usize)> = Vec::new();
    for (size, looks) in looks.iter().enumerate() {
        let sums: Vec<f32> = (0..page.high as i32).map(|y| looks.sum(y)).collect();
        for (y, sum) in sums.iter().enumerate() {
            let near = &sums[y.saturating_sub(4)..(y + 5).min(sums.len())];
            if *sum > 0.5 && near.iter().all(|other| other <= sum) {
                found.push((*sum, y as i32, size));
            }
        }
    }
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    let best = found.first().map_or(0.0, |first| first.0);
    let mut staves: Vec<(i32, Staff)> = Vec::new();
    for (sum, y, size) in found {
        let apart = (5.0 * SPACE * SIZES[size]) as i32;
        if sum < best * 0.12 || staves.iter().any(|(other, _)| (other - y).abs() < apart) {
            continue;
        }
        if let Some(staff) = measure(page, &looks[size], y, SIZES[size]) {
            staves.push((y, staff));
        }
    }
    staves.sort_by_key(|(y, _)| *y);
    staves.into_iter().map(|(_, staff)| staff).collect()
}

/// Follows the lines of a staff and finds where they start and end.
fn measure(page: &Page, looks: &Looks, y: i32, size: f32) -> Option<Staff> {
    let line = looks.follow(y);
    let mut staff = Staff {
        size,
        left: 0.0,
        right: page.wide as f32,
        line,
    };
    let step = 4;
    let ink = |x: usize, index: usize| -> f32 {
        let y = staff.top(x as f32) + index as f32 * staff.space();
        [-1.5, -0.5, 0.0, 0.5, 1.5]
            .map(|by| page.at(x as f32, y + by))
            .into_iter()
            .fold(0.0, f32::max)
    };
    let least = 0.5 * usual(&staff.line, looks, page, ink);
    let least = least.clamp(0.1, 0.25);
    let lines = |x: usize| -> bool {
        let seen = (0..5).filter(|index| ink(x, *index) > least).count();
        let between = (0..4)
            .filter(|index| {
                let y = staff.top(x as f32) + (*index as f32 + 0.5) * staff.space();
                page.at(x as f32, y) < 0.3
            })
            .count();
        seen >= 4 && between >= 1
    };
    let there: Vec<bool> = (0..page.wide).step_by(step).map(lines).collect();
    let (mut best, mut start, mut last, mut count) = ((0, 0, 0), 0, None::<usize>, 0);
    for (index, yes) in there.iter().enumerate() {
        if !yes {
            continue;
        }
        if last.is_none_or(|last| index - last > 15) {
            (start, count) = (index, 0);
        }
        count += 1;
        last = Some(index);
        if count > best.0 {
            best = (count, start, index);
        }
    }
    let (count, from, to) = best;
    if count * step < 15 * SPACE as usize || count * 3 < (to - from) * 2 {
        return None;
    }
    staff.left = (from * step) as f32;
    staff.right = (to * step + step) as f32;
    steady(&mut staff);
    Some(staff)
}

/// How dark the lines of a staff are where it is seen best: a blurred or pale page has grey ones.
fn usual(line: &[f32], looks: &Looks, page: &Page, ink: impl Fn(usize, usize) -> f32) -> f32 {
    let mut strips: Vec<(f32, usize)> = line
        .iter()
        .enumerate()
        .map(|(strip, y)| (looks.get(strip, y.round() as i32), strip))
        .collect();
    strips.sort_by(|a, b| b.0.total_cmp(&a.0));
    let mut inks: Vec<f32> = strips
        .iter()
        .take(strips.len().div_ceil(6))
        .flat_map(|(_, strip)| (strip * STRIP..(strip + 1) * STRIP).step_by(4))
        .filter(|x| *x < page.wide)
        .flat_map(|x| [0, 1, 2, 3, 4].map(|index| ink(x, index)))
        .collect();
    inks.sort_by(f32::total_cmp);
    inks.get(inks.len() / 2).copied().unwrap_or(1.0)
}

/// Straightens the line beyond both ends, where there is nothing to follow, and smooths it.
fn steady(staff: &mut Staff) {
    let strip = |x: f32| ((x / STRIP as f32) as usize).min(staff.line.len() - 1);
    let (from, to) = (strip(staff.left), strip(staff.right - 1.0));
    let line = &mut staff.line;
    let (first, last) = ((from + 1).min(to), to.saturating_sub(1).max(from));
    let (start, end) = (line[first], line[last]);
    line[..first].fill(start);
    line[last..].fill(end);
    let before = line.clone();
    for index in 0..line.len() {
        let near = &before[index.saturating_sub(1)..(index + 2).min(before.len())];
        line[index] = near.iter().sum::<f32>() / near.len() as f32;
    }
}

/// Joins staves that are played together: a line runs down their left end.
pub fn systems(page: &Page, staves: &[Staff]) -> Vec<Vec<usize>> {
    let mut systems: Vec<Vec<usize>> = Vec::new();
    for (index, staff) in staves.iter().enumerate() {
        let joined = index > 0 && {
            let above = &staves[index - 1];
            let level = (above.left - staff.left).abs() < 4.0 * SPACE;
            level && linked(page, above, staff)
        };
        match systems.last_mut() {
            Some(system) if joined => system.push(index),
            _ => systems.push(vec![index]),
        }
    }
    systems
}

/// Follows a line that may lean from the one staff to the other.
fn linked(page: &Page, above: &Staff, below: &Staff) -> bool {
    let left = above.left.min(below.left);
    (-10..=10).any(|by| {
        let mut x = left + by as f32;
        let (from, to) = (above.bottom(x) + 3.0, below.top(x) - 3.0);
        let count = (to - from).max(1.0) as usize;
        let ink = |x: f32, y: f32| page.at(x, y);
        let dark =
            (0..count)
                .filter(|step| {
                    let y = from + *step as f32;
                    let near = [x, x - 1.0, x + 1.0].map(|x| (x, ink(x, y)));
                    let best = near.into_iter().fold((x, 0.0), |best, one| {
                        if one.1 > best.1 + 0.05 {
                            one
                        } else {
                            best
                        }
                    });
                    x = best.0;
                    best.1 > 0.3
                })
                .count();
        dark * 10 > count * 9 && (x - left).abs() < 2.0 * SPACE
    })
}
