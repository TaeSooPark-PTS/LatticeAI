//! Choosing which parts of the screen are worth looking at again.
//!
//! Every frame is compared with the last frame that was *sent*, not with the
//! one before it, so a slow change adds up until it is noticed. Tiles that keep
//! changing, such as a video or a spinner, are looked at less and less often,
//! except where the current target, a redaction or an expected result lies.

/// Edge of one tile in luma pixels.
pub const TILE: usize = 32;
const BLOCK: usize = 8;
const BUSY_OF_16: u32 = 12;
/// Frames of this many pixels are compared by several threads.
const LARGE: usize = 4_000_000;
const THREADS: usize = 4;
const COOLDOWN_MS: [u64; 4] = [250, 500, 1_000, 2_000];

/// How often frames are wanted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// Accessibility events only.
    Idle,
    /// A small overview of the whole window.
    Ambient,
    /// The region around the target.
    ActiveTracking,
    /// The target region right after an action.
    PostAction,
}

/// Longest edge pair of a frame for one pace, `None` for the native region.
pub fn frame_bounds(pace: Pace) -> Option<(u32, u32)> {
    match pace {
        Pace::Idle => None,
        Pace::Ambient => Some((960, 540)),
        Pace::ActiveTracking | Pace::PostAction => Some((256, 256)),
    }
}

/// Frames per second that the power state allows. A rate of 0 means that no frame may be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameRates {
    pub ambient: u32,
    pub region: u32,
}

/// Milliseconds between frames, or `None` when no frame may be taken.
pub fn frame_interval_ms(pace: Pace, rates: FrameRates) -> Option<u32> {
    match pace {
        Pace::Idle => None,
        Pace::Ambient => 1_000_u32.checked_div(rates.ambient),
        Pace::ActiveTracking => 1_000_u32.checked_div(rates.region),
        Pace::PostAction => (rates.region > 0).then_some(16),
    }
}

/// Borrowed 4:2:0 planes with their row strides in bytes.
#[derive(Clone, Copy)]
pub struct Planes<'a> {
    width: usize,
    height: usize,
    luma: &'a [u8],
    luma_stride: usize,
    chroma: &'a [u8],
    chroma_stride: usize,
}

impl std::fmt::Debug for Planes<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Planes({}x{})", self.width, self.height)
    }
}

/// The planes do not hold the frame they claim to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaneError;

fn plane_len(rows: usize, stride: usize, row: usize) -> Option<usize> {
    rows.checked_sub(1)?.checked_mul(stride)?.checked_add(row)
}

impl<'a> Planes<'a> {
    pub fn new(
        (width, height): (usize, usize),
        (luma, luma_stride): (&'a [u8], usize),
        (chroma, chroma_stride): (&'a [u8], usize),
    ) -> Result<Self, PlaneError> {
        let chroma_row = width.div_ceil(2).checked_mul(2).ok_or(PlaneError)?;
        let fits = width > 0
            && height > 0
            && luma_stride >= width
            && chroma_stride >= chroma_row
            && plane_len(height, luma_stride, width).is_some_and(|need| luma.len() >= need)
            && plane_len(height.div_ceil(2), chroma_stride, chroma_row)
                .is_some_and(|need| chroma.len() >= need);
        fits.then_some(Self {
            width,
            height,
            luma,
            luma_stride,
            chroma,
            chroma_stride,
        })
        .ok_or(PlaneError)
    }

    fn luma_row(&self, y: usize) -> &'a [u8] {
        let start = y * self.luma_stride;
        &self.luma[start..start + self.width]
    }

    fn chroma_row(&self, y: usize) -> &'a [u8] {
        let start = y * self.chroma_stride;
        &self.chroma[start..start + self.width.div_ceil(2) * 2]
    }
}

/// A rectangle in luma pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Region {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl Region {
    fn touches(&self, other: &Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }
}

/// How large a difference has to be. All values are per pixel, times 256.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Thresholds {
    pub block_luma: u32,
    pub block_luma_with_edges: u32,
    pub block_edges: u32,
    pub tile_chroma: u32,
}

impl Default for Thresholds {
    fn default() -> Self {
        Self {
            block_luma: 12 * 256,
            block_luma_with_edges: 2 * 256,
            block_edges: 2 * 256,
            tile_chroma: 3 * 256,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Measure {
    luma: u32,
    edges: u32,
    chroma: u32,
}

#[derive(Debug, Clone, Copy, Default)]
struct Activity {
    history: u16,
    level: u8,
    quiet_until_ms: u64,
    unsent: Option<Measure>,
}

/// What one frame contributed.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Delta {
    /// Changed tiles that should be sent, as frame rectangles.
    pub changed: Vec<Region>,
    /// Tiles skipped because they never stop changing.
    pub suppressed: usize,
    /// Pixels that were compared.
    pub compared_px: u64,
}

struct Reference {
    width: usize,
    height: usize,
    luma: Vec<u8>,
    chroma: Vec<u8>,
}

/// Holds the last sent frame and the activity of each tile.
pub struct DeltaGate {
    thresholds: Thresholds,
    reference: Option<Reference>,
    activity: Vec<Activity>,
}

impl std::fmt::Debug for DeltaGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DeltaGate")
            .field("thresholds", &self.thresholds)
            .field("tiles", &self.activity.len())
            .finish_non_exhaustive()
    }
}

impl Default for DeltaGate {
    fn default() -> Self {
        Self::new(Thresholds::default())
    }
}

fn sad(left: &[u8], right: &[u8]) -> u32 {
    left.iter()
        .zip(right)
        .map(|(a, b)| u32::from(a.abs_diff(*b)))
        .sum()
}

/// Whether one row of tiles is byte for byte what was sent last.
fn band_is_same(reference: &Reference, frame: &Planes<'_>, top: usize, height: usize) -> bool {
    let chroma_width = reference.width.div_ceil(2) * 2;
    (top..top + height)
        .all(|y| reference.luma[y * reference.width..][..reference.width] == *frame.luma_row(y))
        && (top / 2..(top + height).div_ceil(2))
            .all(|y| reference.chroma[y * chroma_width..][..chroma_width] == *frame.chroma_row(y))
}

/// For every row of tiles, whether it is inside `within` and byte for byte what was sent last.
fn same_bands(reference: &Reference, frame: &Planes<'_>, within: &Region) -> Vec<bool> {
    let mut same = vec![false; frame.height.div_ceil(TILE)];
    if within.width < frame.width / 2 {
        return same;
    }
    let first = (within.y / TILE).min(same.len());
    let end = (within.y + within.height).div_ceil(TILE).min(same.len());
    let look = |first: usize, bands: &mut [bool]| {
        for (row, same) in bands.iter_mut().enumerate() {
            let top = (first + row) * TILE;
            *same = band_is_same(reference, frame, top, TILE.min(frame.height - top));
        }
    };
    let bands = &mut same[first..end.max(first)];
    if frame.width * bands.len() * TILE < LARGE {
        look(first, bands);
        return same;
    }
    let share = bands.len().div_ceil(THREADS);
    let (own, others) = bands.split_at_mut(share);
    std::thread::scope(|scope| {
        for (part, bands) in others.chunks_mut(share).enumerate() {
            scope.spawn(move || look(first + share * (part + 1), bands));
        }
        look(first, own);
    });
    same
}

fn edge_shift(before: &[u8], after: &[u8]) -> u32 {
    let gradients = |row: &[u8]| -> [i16; BLOCK - 1] {
        std::array::from_fn(|x| i16::from(row[x + 1]) - i16::from(row[x]))
    };
    if before.len() < BLOCK || after.len() < BLOCK {
        return sad(before, after);
    }
    gradients(before)
        .iter()
        .zip(gradients(after))
        .map(|(a, b)| u32::from(a.abs_diff(b)))
        .sum()
}

impl DeltaGate {
    pub fn new(thresholds: Thresholds) -> Self {
        Self {
            thresholds,
            reference: None,
            activity: Vec::new(),
        }
    }

    fn measure(&self, reference: &Reference, frame: &Planes<'_>, tile: &Region) -> (Measure, bool) {
        let mut worst = Measure::default();
        let mut changed = false;
        let limits = &self.thresholds;
        for top in (tile.y..tile.y + tile.height).step_by(BLOCK) {
            let rows = BLOCK.min(tile.y + tile.height - top);
            let mut luma = [0u32; TILE / BLOCK];
            for y in top..top + rows {
                let old = &reference.luma[y * reference.width + tile.x..][..tile.width];
                let new = &frame.luma_row(y)[tile.x..tile.x + tile.width];
                for (sum, (a, b)) in luma
                    .iter_mut()
                    .zip(old.chunks(BLOCK).zip(new.chunks(BLOCK)))
                {
                    *sum += sad(a, b);
                }
            }
            for (index, sum) in luma.into_iter().enumerate() {
                let left = tile.x + index * BLOCK;
                if left >= tile.x + tile.width {
                    break;
                }
                let columns = BLOCK.min(tile.x + tile.width - left);
                let area = (rows * columns) as u32;
                let mean = sum * 256 / area;
                worst.luma = worst.luma.max(mean);
                if mean >= limits.block_luma {
                    changed = true;
                } else if mean >= limits.block_luma_with_edges {
                    let edges: u32 = (top..top + rows)
                        .map(|y| {
                            edge_shift(
                                &reference.luma[y * reference.width + left..][..columns],
                                &frame.luma_row(y)[left..left + columns],
                            )
                        })
                        .sum();
                    let mean = edges * 256 / area;
                    worst.edges = worst.edges.max(mean);
                    changed |= mean >= limits.block_edges;
                }
            }
        }
        let chroma_width = reference.width.div_ceil(2) * 2;
        let (left, right) = (tile.x / 2 * 2, (tile.x + tile.width).div_ceil(2) * 2);
        let (first, last) = (tile.y / 2, (tile.y + tile.height).div_ceil(2));
        let total: u32 = (first..last)
            .map(|y| {
                sad(
                    &reference.chroma[y * chroma_width + left..y * chroma_width + right],
                    &frame.chroma_row(y)[left..right],
                )
            })
            .sum();
        worst.chroma = total * 256 / ((right - left) * (last - first)) as u32;
        changed |= worst.chroma >= limits.tile_chroma;
        (worst, changed)
    }

    /// Compares `frame` with the last sent one.
    ///
    /// `within` limits the comparison to one region. Tiles touching any of
    /// `protected` are never suppressed.
    pub fn observe(
        &mut self,
        frame: &Planes<'_>,
        within: Option<Region>,
        protected: &[Region],
        now_ms: u64,
    ) -> Delta {
        let whole = Region {
            x: 0,
            y: 0,
            width: frame.width,
            height: frame.height,
        };
        let Some(reference) = self
            .reference
            .take_if(|old| old.width == frame.width && old.height == frame.height)
        else {
            self.reference = None;
            return Delta {
                changed: vec![whole],
                suppressed: 0,
                compared_px: 0,
            };
        };
        let within = within.unwrap_or(whole);
        let columns = frame.width.div_ceil(TILE);
        let same_bands = same_bands(&reference, frame, &within);
        let mut delta = Delta::default();
        for (row, same) in same_bands.into_iter().enumerate() {
            for column in 0..columns {
                let tile = Region {
                    x: column * TILE,
                    y: row * TILE,
                    width: TILE.min(frame.width - column * TILE),
                    height: TILE.min(frame.height - row * TILE),
                };
                if !tile.touches(&within) {
                    continue;
                }
                let index = row * columns + column;
                let kept = protected.iter().any(|region| region.touches(&tile));
                if !kept && now_ms < self.activity[index].quiet_until_ms {
                    delta.suppressed += 1;
                    continue;
                }
                let (measure, changed) = if same {
                    (Measure::default(), false)
                } else {
                    self.measure(&reference, frame, &tile)
                };
                delta.compared_px += (tile.width * tile.height) as u64;
                let activity = &mut self.activity[index];
                let moved = changed && activity.unsent != Some(measure);
                activity.unsent = Some(measure);
                activity.history = activity.history << 1 | u16::from(moved);
                if activity.history.count_ones() >= BUSY_OF_16 && moved {
                    activity.quiet_until_ms = now_ms + COOLDOWN_MS[usize::from(activity.level)];
                    activity.level = (activity.level + 1).min(COOLDOWN_MS.len() as u8 - 1);
                } else if activity.history == 0 {
                    activity.level = 0;
                }
                if changed {
                    delta.changed.push(tile);
                }
            }
        }
        self.reference = Some(reference);
        delta
    }

    /// Records that `frame` was sent and is now what others last saw.
    pub fn sent(&mut self, frame: &Planes<'_>) {
        let mut next = self.reference.take().unwrap_or(Reference {
            width: 0,
            height: 0,
            luma: Vec::new(),
            chroma: Vec::new(),
        });
        if (next.width, next.height) != (frame.width, frame.height) {
            let tiles = frame.width.div_ceil(TILE) * frame.height.div_ceil(TILE);
            self.activity = vec![Activity::default(); tiles];
            next.width = frame.width;
            next.height = frame.height;
        }
        next.luma.clear();
        next.chroma.clear();
        for y in 0..frame.height {
            next.luma.extend_from_slice(frame.luma_row(y));
        }
        for y in 0..frame.height.div_ceil(2) {
            next.chroma.extend_from_slice(frame.chroma_row(y));
        }
        for activity in &mut self.activity {
            activity.unsent = None;
        }
        self.reference = Some(next);
    }

    /// Forgets the last frame, for example after the lease ended.
    pub fn clear(&mut self) {
        self.reference = None;
        self.activity.clear();
    }
}
