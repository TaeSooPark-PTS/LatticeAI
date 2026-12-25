//! Turns what the network sees into signs with a place on the staff.

use crate::net::{Net, Seen};
use crate::page::Page;
use crate::staves::TOP;

/// A sign of music, in the order in which the network was taught.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
pub enum Kind {
    Black,
    Half,
    Whole,
    Breve,
    Grace,
    /// A rest: 0 is a whole rest, 1 a half rest, and so on.
    Rest(u8),
    Sharp,
    Flat,
    Natural,
    DoubleSharp,
    DoubleFlat,
    Dot,
    ClefG,
    ClefF,
    ClefC,
    /// A treble clef that sounds an octave lower.
    ClefTenor,
    Digit(u8),
    Common,
    Cut,
    Bar,
    HeavyBar,
    RepeatDot,
    /// The number of a triplet.
    Three,
    /// The number of another group.
    Group,
}

impl Kind {
    pub const ALL: [Self; 40] = [
        Self::Black,
        Self::Half,
        Self::Whole,
        Self::Breve,
        Self::Grace,
        Self::Rest(0),
        Self::Rest(1),
        Self::Rest(2),
        Self::Rest(3),
        Self::Rest(4),
        Self::Rest(5),
        Self::Sharp,
        Self::Flat,
        Self::Natural,
        Self::DoubleSharp,
        Self::DoubleFlat,
        Self::Dot,
        Self::ClefG,
        Self::ClefF,
        Self::ClefC,
        Self::ClefTenor,
        Self::Digit(0),
        Self::Digit(1),
        Self::Digit(2),
        Self::Digit(3),
        Self::Digit(4),
        Self::Digit(5),
        Self::Digit(6),
        Self::Digit(7),
        Self::Digit(8),
        Self::Digit(9),
        Self::Common,
        Self::Cut,
        Self::Bar,
        Self::HeavyBar,
        Self::RepeatDot,
        Self::Three,
        Self::Group,
        Self::Group,
        Self::Group,
    ];

    /// Signs that never stand on the same place as another of their family.
    fn family(self) -> u8 {
        match self {
            Self::Black | Self::Half | Self::Whole | Self::Breve | Self::Grace => 1,
            Self::Rest(_) => 2,
            Self::Sharp | Self::Flat | Self::Natural | Self::DoubleSharp | Self::DoubleFlat => 3,
            Self::Dot | Self::RepeatDot => 4,
            Self::ClefG | Self::ClefF | Self::ClefC | Self::ClefTenor => 5,
            Self::Digit(_) | Self::Common | Self::Cut => 6,
            Self::Bar | Self::HeavyBar => 7,
            Self::Three | Self::Group => 8,
        }
    }

    /// How close two signs of the family can be, across and down, in pixels.
    fn apart(self) -> (f32, f32) {
        match self.family() {
            1 => (6.0, 3.6),
            2 => (7.0, 7.0),
            3 => (5.0, 4.0),
            4 => (3.5, 3.5),
            5 => (14.0, 30.0),
            6 => (6.0, 9.0),
            7 => (3.5, 60.0),
            _ => (8.0, 8.0),
        }
    }
}

/// A sign on a straight staff.
#[derive(Debug, Clone, PartialEq)]
pub struct Sign {
    pub kind: Kind,
    /// Place in the picture of the staff.
    pub x: f32,
    pub y: f32,
    /// How sure the network is, up to 1.
    pub sure: f32,
    pub head: Option<Head>,
}

impl Sign {
    /// Half spaces above the lowest line.
    pub fn step(&self) -> i32 {
        ((TOP + 40.0 - self.y) / 5.0).round() as i32
    }
}

/// What else is known about a note head.
#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    /// Chances of no flag, one flag or beam, two, three and four.
    pub flags: [f32; 5],
    /// Chances of no stem, a stem that goes up, and one that goes down.
    pub stem: [f32; 3],
    /// Chance that a bow to the next note starts here, and that one ends here.
    pub bow: [f32; 2],
}

fn chance(value: f32) -> f32 {
    1.0 / (1.0 + (-value).exp())
}

fn shares<const N: usize>(values: &[f32]) -> [f32; N] {
    let most = values.iter().copied().fold(f32::MIN, f32::max);
    let mut out = [0.0; N];
    let mut whole = 0.0;
    for (out, value) in out.iter_mut().zip(values) {
        *out = (value - most).exp();
        whole += *out;
    }
    out.map(|value| value / whole)
}

/// Finds every sign on the straight picture of a staff.
pub fn find(net: &Net, strip: &Page, least: f32) -> Vec<Sign> {
    let seen = net.look(strip.wide, strip.high, &strip.ink);
    let limit = (least / (1.0 - least)).ln();
    let mut signs = Vec::new();
    let heat = &seen.heat;
    for y in 1..heat.high - 1 {
        for x in 1..heat.wide - 1 {
            for (index, value) in heat.at(x, y).iter().enumerate() {
                if *value < limit {
                    continue;
                }
                let around = |by_x: usize, by_y: usize| heat.at(x + by_x - 1, y + by_y - 1)[index];
                let highest = (0..9).all(|place| {
                    let other = around(place % 3, place / 3);
                    other < *value || (other == *value && place >= 4)
                });
                let Some(kind) = Kind::ALL.get(index).copied().filter(|_| highest) else {
                    continue;
                };
                let shift = |before: f32, after: f32| {
                    let bend = before + after - 2.0 * value;
                    if bend < -1e-3 {
                        (0.5 * (before - after) / bend).clamp(-0.5, 0.5)
                    } else {
                        0.0
                    }
                };
                let across = shift(around(0, 1), around(2, 1));
                let down = shift(around(1, 0), around(1, 2));
                signs.push(Sign {
                    kind,
                    x: 2.0 * (x as f32 + across),
                    y: 2.0 * (y as f32 + down),
                    sure: chance(*value),
                    head: (kind.family() == 1).then(|| head(net, &seen, x, y)),
                });
            }
        }
    }
    signs.sort_by(|a, b| b.sure.total_cmp(&a.sure));
    let mut kept: Vec<Sign> = Vec::with_capacity(signs.len());
    for sign in signs {
        let (across, down) = sign.kind.apart();
        let taken = kept.iter().any(|other| {
            other.kind.family() == sign.kind.family()
                && (other.x - sign.x).abs() < across
                && (other.y - sign.y).abs() < down
        });
        if !taken {
            kept.push(sign);
        }
    }
    kept.sort_by(|a, b| a.x.total_cmp(&b.x));
    kept
}

fn head(net: &Net, seen: &Seen, x: usize, y: usize) -> Head {
    let values = net.details(seen, x, y);
    Head {
        flags: shares(&values[..5]),
        stem: shares(&values[5..8]),
        bow: [chance(values[8]), chance(values[9])],
    }
}
