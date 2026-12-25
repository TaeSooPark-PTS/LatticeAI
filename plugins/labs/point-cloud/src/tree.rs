//! An octree whose tiles add up: every tile holds points that no other tile has.

use serde::{Deserialize, Serialize};

use crate::Problem;

/// Bits of one coordinate.
pub const BITS: u32 = 21;
/// Points after which a tile is split.
pub const FULL: usize = 6_000;
/// Leftovers this small stay in the tile above instead of becoming a tile.
const CRUMB: usize = 300;
/// Most points in one tile.
pub const MOST_IN_TILE: usize = FULL + 8 * CRUMB;
/// Finest grid of a tile from which one point per cell is taken, as a power of two.
const FINEST: u32 = 10;
const TAKEN: u32 = 1 << 31;

/// A point: its place in Morton order as two words, and what it carries.
pub type Dot = [u32; 3];

/// One tile. Tiles stand in the order parent, then children from the first to the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Node {
    pub level: u32,
    /// Corner of its cube, in steps.
    pub corner: [u32; 3],
    /// One bit for each child that exists.
    pub children: u8,
    pub count: u16,
}

impl Node {
    /// Width of the cube, in steps.
    pub fn width(&self) -> u32 {
        1 << (BITS - self.level)
    }
}

fn spread(value: u32) -> u64 {
    let mut value = u64::from(value) & 0x1f_ffff;
    value = (value | value << 32) & 0x001f_0000_0000_ffff;
    value = (value | value << 16) & 0x001f_0000_ff00_00ff;
    value = (value | value << 8) & 0x100f_00f0_0f00_f00f;
    value = (value | value << 4) & 0x10c3_0c30_c30c_30c3;
    (value | value << 2) & 0x1249_2492_4924_9249
}

fn gather(value: u64) -> u32 {
    let mut value = value & 0x1249_2492_4924_9249;
    value = (value | value >> 2) & 0x10c3_0c30_c30c_30c3;
    value = (value | value >> 4) & 0x100f_00f0_0f00_f00f;
    value = (value | value >> 8) & 0x001f_0000_ff00_00ff;
    value = (value | value >> 16) & 0x001f_0000_0000_ffff;
    (value | value >> 32) as u32 & 0x1f_ffff
}

/// Makes a point from its place in steps.
pub fn dot(at: [u32; 3], paint: u32) -> Dot {
    let key = spread(at[0]) | spread(at[1]) << 1 | spread(at[2]) << 2;
    [(key >> 32) as u32, key as u32, paint]
}

fn key(dot: &Dot) -> u64 {
    u64::from(dot[0] & !TAKEN) << 32 | u64::from(dot[1])
}

/// The place of a point in steps.
pub fn place(dot: &Dot) -> [u32; 3] {
    let key = key(dot);
    [gather(key), gather(key >> 1), gather(key >> 2)]
}

/// Takes the tiles, one by one.
pub type Taker<'a> = dyn FnMut(&Node, &[Dot]) -> Result<(), Problem> + 'a;

struct Grower<'a, 'b> {
    nodes: Vec<Node>,
    tile: &'a mut Taker<'b>,
    merged: &'a mut u64,
    hand: Vec<Dot>,
}

/// Sorts the points into tiles and hands over each of them.
pub fn build(
    dots: &mut [Dot],
    tile: &mut Taker<'_>,
    merged: &mut u64,
) -> Result<Vec<Node>, Problem> {
    dots.sort_unstable();
    let mut grower = Grower {
        nodes: Vec::new(),
        tile,
        merged,
        hand: Vec::with_capacity(MOST_IN_TILE),
    };
    grower.grow(dots, 0)?;
    Ok(grower.nodes)
}

/// Lengths of the runs of points in the same cell, when it is cut at `shift`.
fn runs(dots: &[Dot], shift: u32) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut from = 0;
    std::iter::from_fn(move || {
        let first = key(dots.get(from)?) >> shift;
        let rest = &dots[from..];
        let length = rest.partition_point(|dot| key(dot) >> shift == first);
        let run = (from, from + length);
        from += length;
        Some(run)
    })
}

impl Grower<'_, '_> {
    fn grow(&mut self, dots: &mut [Dot], level: u32) -> Result<(), Problem> {
        let index = self.nodes.len();
        let corner = dots.first().map_or([0; 3], place);
        let mask = !((1u32 << (BITS - level)) - 1);
        self.nodes.push(Node {
            level,
            corner: corner.map(|value| value & mask),
            children: 0,
            count: 0,
        });
        if dots.len() > FULL && level < BITS {
            self.take(dots, level);
        } else {
            let end = dots.len().min(FULL);
            *self.merged += (dots.len() - end) as u64;
            dots[..end].iter_mut().for_each(|dot| dot[0] |= TAKEN);
        }
        self.hand.clear();
        let mut left = 0;
        for from in 0..dots.len() {
            let mut dot = dots[from];
            if dot[0] & TAKEN != 0 {
                dot[0] &= !TAKEN;
                self.hand.push(dot);
            } else {
                dots[left] = dot;
                left += 1;
            }
        }
        self.nodes[index].count = self.hand.len() as u16;
        (self.tile)(&self.nodes[index], &self.hand)?;
        if level == BITS || self.hand.len() >= dots.len() {
            return Ok(());
        }
        let shift = 3 * (BITS - level - 1);
        let mut rest = &mut dots[..left];
        while let Some(first) = rest.first() {
            let first = key(first) >> shift;
            let length = rest.partition_point(|dot| key(dot) >> shift == first);
            let (child, others) = rest.split_at_mut(length);
            self.nodes[index].children |= 1 << (first & 7);
            self.grow(child, level + 1)?;
            rest = others;
        }
        Ok(())
    }

    /// Marks the points of this tile: the middle one of each cell of the finest grid that fits.
    fn take(&self, dots: &mut [Dot], level: u32) {
        let below = 3 * (BITS - level);
        let shift = (1..=FINEST.min(BITS - level))
            .rev()
            .map(|grid| below - 3 * grid)
            .find(|shift| runs(dots, *shift).take(FULL + 1).count() <= FULL)
            .unwrap_or(below);
        let chosen: Vec<usize> = runs(dots, shift)
            .map(|(from, to)| from + (to - from) / 2)
            .collect();
        let octant = below - 3;
        let mut next = 0;
        let parts: Vec<_> = runs(dots, octant).collect();
        for (from, to) in parts {
            let taken = chosen[next..].partition_point(|index| *index < to);
            if to - from - taken <= CRUMB {
                dots[from..to].iter_mut().for_each(|dot| dot[0] |= TAKEN);
            } else {
                for index in &chosen[next..next + taken] {
                    dots[*index][0] |= TAKEN;
                }
            }
            next += taken;
        }
    }
}

/// Bytes of one point in a tile of this level: its place inside the cube, then what it carries.
pub fn stride(level: u32) -> usize {
    if BITS - level > 16 {
        13
    } else {
        10
    }
}

/// Writes the points of a tile without losing a step.
pub fn pack(node: &Node, dots: &[Dot]) -> Vec<u8> {
    let wide = stride(node.level) == 13;
    let mut bytes = Vec::with_capacity(dots.len() * stride(node.level));
    for dot in dots {
        let at = place(dot);
        for (value, corner) in at.iter().zip(node.corner) {
            let inside = (value - corner).to_le_bytes();
            bytes.extend_from_slice(&inside[..if wide { 3 } else { 2 }]);
        }
        bytes.extend_from_slice(&dot[2].to_le_bytes());
    }
    bytes
}

/// A point of a tile: its place in steps, and what it carries.
pub type Unpacked = ([u32; 3], [u8; 4]);

/// Reads the points of a tile again.
pub fn unpack<'a>(node: &'a Node, bytes: &'a [u8]) -> impl Iterator<Item = Unpacked> + 'a {
    let stride = stride(node.level);
    let wide = stride == 13;
    bytes.chunks_exact(stride).map(move |point| {
        let at = [0, 1, 2].map(|axis| {
            let value = if wide {
                let from = axis * 3;
                u32::from_le_bytes([point[from], point[from + 1], point[from + 2], 0])
            } else {
                u32::from(u16::from_le_bytes([point[axis * 2], point[axis * 2 + 1]]))
            };
            node.corner[axis] + value
        });
        let end = stride - 4;
        (
            at,
            [point[end], point[end + 1], point[end + 2], point[end + 3]],
        )
    })
}

/// The tree in three bytes for each tile.
pub fn shorten(nodes: &[Node]) -> Vec<u8> {
    nodes
        .iter()
        .flat_map(|node| {
            let [low, high] = node.count.to_le_bytes();
            [node.children, low, high]
        })
        .collect()
}

/// The tree from its short form.
pub fn lengthen(bytes: &[u8]) -> Option<Vec<Node>> {
    let mut nodes = Vec::with_capacity(bytes.len() / 3);
    let mut open = vec![(0, [0; 3])];
    for part in bytes.chunks(3) {
        let &[children, low, high] = part else {
            return None;
        };
        let (level, corner): (u32, [u32; 3]) = open.pop()?;
        nodes.push(Node {
            level,
            corner,
            children,
            count: u16::from_le_bytes([low, high]),
        });
        if children != 0 && level >= BITS {
            return None;
        }
        for child in (0..8).rev().filter(|child| children >> child & 1 == 1) {
            let half = 1 << (BITS - level - 1);
            let at = [0, 1, 2].map(|axis| corner[axis] + (child >> axis & 1) * half);
            open.push((level + 1, at));
        }
    }
    open.is_empty().then_some(nodes)
}
