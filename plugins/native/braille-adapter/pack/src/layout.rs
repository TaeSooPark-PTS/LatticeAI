//! Where a display keeps its cells and keys, read from its own HID description.

use std::collections::BTreeSet;

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

use crate::cell::Cell;

const BRAILLE: u32 = 0x41;
const DISPLAY: u32 = 0x1;
const CELLS: [u32; 2] = [0x3, 0x4];
const ROUTER_KEY: u32 = 0x100;
const MAX_CELLS: usize = 1_024;
const MAX_BITS: usize = 8 * 4_096;

/// A key of a display.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Key {
    /// Back to the text before.
    Back,
    /// On to the text after.
    Forward,
    First,
    /// The key over a cell, counted from 0.
    Cell(usize),
    /// Another key, by its number in the HID braille table.
    Other(u32),
}

fn key(usage: u32) -> Key {
    match usage {
        0x211 | 0x213 | 0x216 | 0x218 | 0x21a | 0x21c => Key::Back,
        0x209 | 0x212 | 0x214 | 0x217 | 0x219 | 0x21b | 0x21d => Key::Forward,
        0x210 | 0x215 => Key::First,
        other => Key::Other(other),
    }
}

#[derive(Debug, Clone)]
struct Row {
    report: u8,
    bit: usize,
    count: usize,
}

#[derive(Debug, Clone)]
struct Keys {
    report: u8,
    bit: usize,
    size: usize,
    count: usize,
    /// Keys in their order. In a list of pressed keys the values count from `least`.
    keys: Vec<Key>,
    list: bool,
    least: i64,
}

/// What a display can show and which keys it has.
#[derive(Debug, Clone, Default)]
pub struct Layout {
    rows: Vec<Row>,
    keys: Vec<Keys>,
    outputs: Vec<(u8, usize)>,
    numbered: bool,
}

#[derive(Debug, Clone, Default)]
struct Globals {
    page: u32,
    least: i64,
    size: usize,
    count: usize,
    report: u8,
}

fn broken(reason: &str) -> PackError {
    PackError::new(
        ErrorCode::Unsupported,
        format!("the device describes itself in a way that cannot be used: {reason}"),
    )
}

/// The place of the next field in a report, which grows by `bits`.
fn advance(reports: &mut Vec<(u8, usize)>, report: u8, bits: usize) -> PackResult<usize> {
    let place = reports.iter().position(|(id, _)| *id == report);
    let place = place.unwrap_or_else(|| {
        reports.push((report, 0));
        reports.len() - 1
    });
    let start = reports[place].1;
    let end = start.checked_add(bits).filter(|end| *end <= MAX_BITS);
    reports[place].1 = end.ok_or_else(|| broken("a report is too large"))?;
    Ok(start)
}

fn signed(data: u32, bytes: usize) -> i64 {
    match bytes {
        1 => i64::from(data as u8 as i8),
        2 => i64::from(data as u16 as i16),
        _ => i64::from(data as i32),
    }
}

impl Layout {
    /// Reads a HID report descriptor. Only braille displays are accepted.
    pub fn read(descriptor: &[u8]) -> PackResult<Self> {
        let mut layout = Self::default();
        let mut globals = Globals::default();
        let mut kept = Vec::new();
        let mut usages: Vec<u32> = Vec::new();
        let mut first = None;
        let mut inside: Vec<bool> = Vec::new();
        let mut inputs = Vec::new();
        let mut routers = 0;
        let mut at = 0;
        while let Some(&head) = descriptor.get(at) {
            if head == 0xfe {
                let length = descriptor
                    .get(at + 1)
                    .ok_or_else(|| broken("it is cut off"))?;
                at += 3 + usize::from(*length);
                continue;
            }
            let length = [0, 1, 2, 4][usize::from(head & 3)];
            let bytes = descriptor.get(at + 1..at + 1 + length);
            let bytes = bytes.ok_or_else(|| broken("it is cut off"))?;
            let data = bytes
                .iter()
                .rev()
                .fold(0_u32, |data, byte| data << 8 | u32::from(*byte));
            at += 1 + length;
            let usage = if length == 4 {
                data
            } else {
                globals.page << 16 | data
            };
            let number = data as usize;
            match head & 0xfc {
                0x04 => globals.page = data,
                0x14 => globals.least = signed(data, length),
                0x74 => globals.size = number.min(MAX_BITS + 1),
                0x94 => globals.count = number.min(MAX_BITS + 1),
                0x84 => {
                    globals.report = data as u8;
                    layout.numbered = true;
                }
                0xa4 if kept.len() < 64 => kept.push(globals.clone()),
                0xb4 => globals = kept.pop().ok_or_else(|| broken("a state is missing"))?,
                0x08 if usages.len() < MAX_BITS => usages.push(usage),
                0x18 => first = Some(usage),
                0x28 => {
                    let from = first.take().ok_or_else(|| broken("a range has no start"))?;
                    if usage
                        .checked_sub(from)
                        .is_none_or(|span| span as usize > MAX_BITS)
                    {
                        return Err(broken("a range is wrong"));
                    }
                    usages.extend(from..=usage);
                }
                0xa0 => {
                    let outer = inside.last().copied().unwrap_or(false);
                    inside.push(outer || usages.first() == Some(&(BRAILLE << 16 | DISPLAY)));
                    usages.clear();
                    first = None;
                }
                0xc0 => {
                    inside.pop().ok_or_else(|| broken("a group is missing"))?;
                    usages.clear();
                    first = None;
                }
                kind @ (0x80 | 0x90 | 0xb0) => {
                    let bits = globals.size * globals.count;
                    let known = inside.last() == Some(&true);
                    if kind == 0x90 {
                        let bit = advance(&mut layout.outputs, globals.report, bits)?;
                        let cells = usages.first().is_some_and(|usage| {
                            usage >> 16 == BRAILLE && CELLS.contains(&(usage & 0xffff))
                        });
                        if known && cells && data & 1 == 0 {
                            if globals.size != 8 || globals.count == 0 || globals.count > MAX_CELLS
                            {
                                return Err(broken("its cells are not bytes"));
                            }
                            layout.rows.push(Row {
                                report: globals.report,
                                bit,
                                count: globals.count,
                            });
                        }
                    } else if kind == 0x80 {
                        let bit = advance(&mut inputs, globals.report, bits)?;
                        if known && data & 1 == 0 {
                            layout.add_keys(&globals, bit, &usages, data & 2 == 0, &mut routers);
                        }
                    }
                    usages.clear();
                    first = None;
                }
                _ => {}
            }
        }
        if layout.rows.is_empty() {
            return Err(PackError::unsupported(
                "the device is not a HID braille display",
            ));
        }
        if layout.rows.iter().any(|row| row.bit % 8 != 0) {
            return Err(broken("its cells do not begin at a byte"));
        }
        Ok(layout)
    }

    fn add_keys(
        &mut self,
        globals: &Globals,
        bit: usize,
        usages: &[u32],
        list: bool,
        routers: &mut usize,
    ) {
        let Some(last) = usages.last() else {
            return;
        };
        if globals.size == 0 || globals.size > 32 {
            return;
        }
        let count = if list { usages.len() } else { globals.count };
        let mut keys = Vec::with_capacity(count);
        for place in 0..count {
            // WHY: HID repeats the last name when a field has more parts than names.
            let usage = usages.get(place).unwrap_or(last);
            if usage >> 16 == BRAILLE && usage & 0xffff == ROUTER_KEY {
                keys.push(Key::Cell(*routers));
                *routers += 1;
            } else if usage >> 16 == BRAILLE {
                keys.push(key(usage & 0xffff));
            } else {
                keys.push(Key::Other(*usage));
            }
        }
        self.keys.push(Keys {
            report: globals.report,
            bit,
            size: globals.size,
            count: globals.count,
            keys,
            list,
            least: globals.least,
        });
    }

    /// Cells in one row.
    pub fn width(&self) -> usize {
        self.rows.iter().map(|row| row.count).min().unwrap_or(0)
    }

    pub fn height(&self) -> usize {
        self.rows.len()
    }

    /// The reports that show these lines. Each begins with its number.
    pub fn write(&self, lines: &[&[Cell]]) -> Vec<Vec<u8>> {
        let mut reports = Vec::new();
        for (id, bits) in &self.outputs {
            if !self.rows.iter().any(|row| row.report == *id) {
                continue;
            }
            let mut report = vec![0; 1 + bits.div_ceil(8)];
            report[0] = *id;
            for (row, line) in self.rows.iter().zip(lines) {
                if row.report == *id {
                    let start = 1 + row.bit / 8;
                    for (place, cell) in report[start..start + row.count].iter_mut().zip(*line) {
                        *place = *cell;
                    }
                }
            }
            reports.push(report);
        }
        reports
    }

    /// Takes a report into the set of keys that are down, and gives the ones just pressed.
    pub fn pressed(&self, report: &[u8], down: &mut BTreeSet<Key>) -> Vec<Key> {
        let (id, body) = match report.split_first() {
            Some((id, body)) if self.numbered => (*id, body),
            _ => (0, report),
        };
        let mut found = Vec::new();
        for field in self.keys.iter().filter(|field| field.report == id) {
            let value = |place: usize| {
                let start = field.bit + place * field.size;
                (0..field.size).fold(0_u32, |value, bit| {
                    let bit_at = start + bit;
                    let set = body
                        .get(bit_at / 8)
                        .is_some_and(|byte| byte >> (bit_at % 8) & 1 == 1);
                    value | u32::from(set) << bit
                })
            };
            let now: BTreeSet<Key> = if field.list {
                let place = |value: u32| usize::try_from(i64::from(value) - field.least).ok();
                (0..field.count)
                    .filter_map(|at| field.keys.get(place(value(at))?).copied())
                    .collect()
            } else {
                let on = field
                    .keys
                    .iter()
                    .enumerate()
                    .filter(|(at, _)| value(*at) != 0);
                on.map(|(_, key)| *key).collect()
            };
            for key in &field.keys {
                if !now.contains(key) {
                    down.remove(key);
                }
            }
            found.extend(now.into_iter().filter(|key| down.insert(*key)));
        }
        found
    }
}
