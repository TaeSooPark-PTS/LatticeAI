//! Color spaces: which light a code value means.
//!
//! Powers and logarithms come from `libm`, because those of the standard library differ in the
//! last digits from one system to the next, and a graded picture must be the same everywhere.

use libm::{exp2f, log10f, log2f, powf};
use serde::{Deserialize, Serialize};

pub type Rgb = [f32; 3];
type Matrix = [[f64; 3]; 3];

const D65: [f64; 2] = [0.3127, 0.3290];
const ACES_WHITE: [f64; 2] = [0.32168, 0.33767];

/// Chromaticities of red, green, blue and white.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Primaries {
    red: [f64; 2],
    green: [f64; 2],
    blue: [f64; 2],
    white: [f64; 2],
}

const REC709: Primaries = Primaries {
    red: [0.64, 0.33],
    green: [0.30, 0.60],
    blue: [0.15, 0.06],
    white: D65,
};
const REC2020: Primaries = Primaries {
    red: [0.708, 0.292],
    green: [0.170, 0.797],
    blue: [0.131, 0.046],
    white: D65,
};
const P3: Primaries = Primaries {
    red: [0.680, 0.320],
    green: [0.265, 0.690],
    blue: [0.150, 0.060],
    white: D65,
};
const AP0: Primaries = Primaries {
    red: [0.7347, 0.2653],
    green: [0.0, 1.0],
    blue: [0.0001, -0.0770],
    white: ACES_WHITE,
};
const AP1: Primaries = Primaries {
    red: [0.713, 0.293],
    green: [0.165, 0.830],
    blue: [0.128, 0.044],
    white: ACES_WHITE,
};
const S_GAMUT3_CINE: Primaries = Primaries {
    red: [0.766, 0.275],
    green: [0.225, 0.800],
    blue: [0.089, -0.087],
    white: D65,
};
const ALEXA_WIDE_GAMUT3: Primaries = Primaries {
    red: [0.6840, 0.3130],
    green: [0.2210, 0.8480],
    blue: [0.0861, -0.1020],
    white: D65,
};
const V_GAMUT: Primaries = Primaries {
    red: [0.730, 0.280],
    green: [0.165, 0.840],
    blue: [0.100, -0.030],
    white: D65,
};

/// A color space with its encoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    Srgb,
    /// Rec.709 as a display shows it, with the 2.4 gamma of BT.1886.
    #[default]
    Rec709,
    /// Rec.2020 with the 2.4 gamma of BT.1886.
    Rec2020,
    DisplayP3,
    LinearRec709,
    /// ACES2065-1: linear light with AP0 primaries.
    Aces2065,
    /// Linear light with AP1 primaries.
    Acescg,
    Acescc,
    Acescct,
    /// S-Log3 with S-Gamut3.Cine.
    Slog3,
    /// LogC3 at EI 800 with ALEXA Wide Gamut 3.
    Logc3,
    /// V-Log with V-Gamut.
    Vlog,
}

impl Space {
    fn primaries(self) -> Primaries {
        match self {
            Self::Srgb | Self::Rec709 | Self::LinearRec709 => REC709,
            Self::Rec2020 => REC2020,
            Self::DisplayP3 => P3,
            Self::Aces2065 => AP0,
            Self::Acescg | Self::Acescc | Self::Acescct => AP1,
            Self::Slog3 => S_GAMUT3_CINE,
            Self::Logc3 => ALEXA_WIDE_GAMUT3,
            Self::Vlog => V_GAMUT,
        }
    }

    /// Weights of red and blue in the luma signal of a video in this space.
    pub fn luma_weights(self) -> (f32, f32) {
        match self {
            Self::Rec2020 => (0.2627, 0.0593),
            _ => (0.2126, 0.0722),
        }
    }

    /// Code value to linear light.
    pub fn decode(self, value: f32) -> f32 {
        match self {
            Self::LinearRec709 | Self::Aces2065 | Self::Acescg => value,
            Self::Rec709 | Self::Rec2020 => value.signum() * powf(value.abs(), 2.4),
            Self::Srgb | Self::DisplayP3 => {
                let size = value.abs();
                let light = if size <= 0.040_45 {
                    size / 12.92
                } else {
                    powf((size + 0.055) / 1.055, 2.4)
                };
                light.copysign(value)
            }
            Self::Acescc => {
                let light = exp2f(value * 17.52 - 9.72);
                if value <= (9.72 - 15.0) / 17.52 {
                    (light - 2.0_f32.powi(-16)) * 2.0
                } else {
                    light
                }
            }
            Self::Acescct => {
                if value <= 0.155_251_14 {
                    (value - 0.072_905_53) / 10.540_237
                } else {
                    exp2f(value * 17.52 - 9.72)
                }
            }
            Self::Slog3 => {
                if value >= 171.210_3 / 1_023.0 {
                    powf(10.0, (value * 1_023.0 - 420.0) / 261.5) * 0.19 - 0.01
                } else {
                    (value * 1_023.0 - 95.0) * 0.011_25 / (171.210_3 - 95.0)
                }
            }
            Self::Logc3 => {
                if value > 5.367_655 * 0.010_591 + 0.092_809 {
                    (powf(10.0, (value - 0.385_537) / 0.247_190) - 0.052_272) / 5.555_556
                } else {
                    (value - 0.092_809) / 5.367_655
                }
            }
            Self::Vlog => {
                if value < 0.181 {
                    (value - 0.125) / 5.6
                } else {
                    powf(10.0, (value - 0.598_206) / 0.241_514) - 0.008_73
                }
            }
        }
    }

    /// Linear light to code value.
    pub fn encode(self, light: f32) -> f32 {
        match self {
            Self::LinearRec709 | Self::Aces2065 | Self::Acescg => light,
            Self::Rec709 | Self::Rec2020 => light.signum() * powf(light.abs(), 1.0 / 2.4),
            Self::Srgb | Self::DisplayP3 => {
                let size = light.abs();
                let value = if size <= 0.003_130_8 {
                    size * 12.92
                } else {
                    1.055 * powf(size, 1.0 / 2.4) - 0.055
                };
                value.copysign(light)
            }
            Self::Acescc => {
                let tiny = 2.0_f32.powi(-16);
                let light = if light < 2.0 * tiny {
                    tiny + light.max(0.0) / 2.0
                } else {
                    light
                };
                (log2f(light) + 9.72) / 17.52
            }
            Self::Acescct => {
                if light <= 0.007_812_5 {
                    10.540_237 * light + 0.072_905_53
                } else {
                    (log2f(light) + 9.72) / 17.52
                }
            }
            Self::Slog3 => {
                if light >= 0.011_25 {
                    (420.0 + log10f((light + 0.01) / 0.19) * 261.5) / 1_023.0
                } else {
                    (light * (171.210_3 - 95.0) / 0.011_25 + 95.0) / 1_023.0
                }
            }
            Self::Logc3 => {
                if light > 0.010_591 {
                    0.247_190 * log10f(5.555_556 * light + 0.052_272) + 0.385_537
                } else {
                    5.367_655 * light + 0.092_809
                }
            }
            Self::Vlog => {
                if light < 0.01 {
                    5.6 * light + 0.125
                } else {
                    0.241_514 * log10f(light + 0.008_73) + 0.598_206
                }
            }
        }
    }
}

/// Turns linear light of one space into linear light of another.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Convert([[f32; 3]; 3]);

impl Convert {
    pub const SAME: Self = Self([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);

    /// Different white points are matched after Bradford.
    pub fn between(from: Space, to: Space) -> Self {
        let (from, to) = (from.primaries(), to.primaries());
        if from == to {
            return Self::SAME;
        }
        let adapt = adaptation(from.white, to.white);
        Self::of(product(
            &inverse(&to_xyz(to)),
            &product(&adapt, &to_xyz(from)),
        ))
    }

    /// Makes light of this color temperature look like D65, in the space `within`.
    pub fn white_balance(kelvin: f64, within: Space) -> Self {
        let primaries = within.primaries();
        let to_xyz = to_xyz(primaries);
        let adapt = adaptation(daylight(kelvin), daylight(6_504.0));
        Self::of(product(&inverse(&to_xyz), &product(&adapt, &to_xyz)))
    }

    fn of(matrix: Matrix) -> Self {
        Self(matrix.map(|row| row.map(|value| value as f32)))
    }

    #[inline]
    pub fn apply(&self, color: Rgb) -> Rgb {
        self.0
            .map(|row| row[0] * color[0] + row[1] * color[1] + row[2] * color[2])
    }
}

/// Chromaticity of daylight, and of a glowing body below 4000 K.
fn daylight(kelvin: f64) -> [f64; 2] {
    let t = kelvin.clamp(2_000.0, 25_000.0);
    let cubic = |c: [f64; 4]| c[0] / t.powi(3) + c[1] / t.powi(2) + c[2] / t + c[3];
    let locus = |x: f64| -3.0 * x * x + 2.870 * x - 0.275;
    let day = if t <= 7_000.0 {
        cubic([-4.607e9, 2.967_8e6, 99.11, 0.244_063])
    } else {
        cubic([-2.006_4e9, 1.901_8e6, 247.48, 0.237_040])
    };
    if t >= 4_500.0 {
        return [day, locus(day)];
    }
    let x = cubic([-0.266_123_9e9, -0.234_358_0e6, 0.877_695_6e3, 0.179_910]);
    let y = if t <= 2_222.0 {
        -1.106_381_4 * x.powi(3) - 1.348_110_2 * x * x + 2.185_558_32 * x - 0.202_196_83
    } else {
        -0.954_947_6 * x.powi(3) - 1.374_185_93 * x * x + 2.091_370_15 * x - 0.167_488_67
    };
    // WHY: both curves run next to each other; blending them keeps a slider from jumping.
    let part = ((t - 4_000.0) / 500.0).clamp(0.0, 1.0);
    [x + (day - x) * part, y + (locus(day) - y) * part]
}

fn xyz(chromaticity: [f64; 2]) -> [f64; 3] {
    let [x, y] = chromaticity;
    [x / y, 1.0, (1.0 - x - y) / y]
}

fn to_xyz(primaries: Primaries) -> Matrix {
    let columns = [primaries.red, primaries.green, primaries.blue].map(xyz);
    let matrix = transpose(&columns);
    let scale = times(&inverse(&matrix), xyz(primaries.white));
    matrix.map(|row| [row[0] * scale[0], row[1] * scale[1], row[2] * scale[2]])
}

fn adaptation(from: [f64; 2], to: [f64; 2]) -> Matrix {
    const BRADFORD: Matrix = [
        [0.8951, 0.2664, -0.1614],
        [-0.7502, 1.7135, 0.0367],
        [0.0389, -0.0685, 1.0296],
    ];
    let (from, to) = (times(&BRADFORD, xyz(from)), times(&BRADFORD, xyz(to)));
    let mut scaled = BRADFORD;
    for (row, (from, to)) in scaled.iter_mut().zip(from.iter().zip(to)) {
        row.iter_mut().for_each(|value| *value *= to / from);
    }
    product(&inverse(&BRADFORD), &scaled)
}

fn transpose(m: &Matrix) -> Matrix {
    std::array::from_fn(|row| std::array::from_fn(|column| m[column][row]))
}

fn times(m: &Matrix, v: [f64; 3]) -> [f64; 3] {
    m.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2])
}

fn product(a: &Matrix, b: &Matrix) -> Matrix {
    let b = transpose(b);
    std::array::from_fn(|row| times(&b, a[row]))
}

fn inverse(m: &Matrix) -> Matrix {
    let minor = |row: usize, column: usize| {
        let at = |r: usize, c: usize| m[(row + r) % 3][(column + c) % 3];
        at(1, 1) * at(2, 2) - at(1, 2) * at(2, 1)
    };
    let determinant: f64 = (0..3).map(|column| m[0][column] * minor(0, column)).sum();
    std::array::from_fn(|row| std::array::from_fn(|column| minor(column, row) / determinant))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: [Space; 12] = [
        Space::Srgb,
        Space::Rec709,
        Space::Rec2020,
        Space::DisplayP3,
        Space::LinearRec709,
        Space::Aces2065,
        Space::Acescg,
        Space::Acescc,
        Space::Acescct,
        Space::Slog3,
        Space::Logc3,
        Space::Vlog,
    ];

    #[test]
    fn gray_has_the_published_code_values() {
        for (space, light, value) in [
            (Space::Acescct, 0.18, 0.413_588_4),
            (Space::Acescc, 0.18, 0.413_588_4),
            (Space::Slog3, 0.18, 420.0 / 1_023.0),
            (Space::Slog3, 0.0, 95.0 / 1_023.0),
            (Space::Logc3, 0.18, 0.391_007),
            (Space::Vlog, 0.18, 0.423_31),
            (Space::Srgb, 0.214_041, 0.5),
            (Space::Rec709, 0.189_465, 0.5),
        ] {
            let error = (space.encode(light) - value).abs();
            assert!(error < 1e-4, "{space:?} at {light}: off by {error}");
        }
    }

    #[test]
    fn every_encoding_comes_back() {
        for space in ALL {
            for step in 0..=1_000 {
                let light = step as f32 / 250.0;
                let back = space.decode(space.encode(light));
                assert!(
                    (back - light).abs() <= 2e-4 * light.max(0.05),
                    "{space:?} {light} {back}"
                );
            }
        }
    }

    #[test]
    fn matrices_match_the_published_ones() {
        let rec709_to_ap1 = [
            [0.613_10, 0.339_52, 0.047_38],
            [0.070_19, 0.916_35, 0.013_45],
            [0.020_62, 0.109_57, 0.869_81],
        ];
        let ap0_to_ap1 = [
            [1.451_439_3, -0.236_510_75, -0.214_928_57],
            [-0.076_553_77, 1.176_229_7, -0.099_675_93],
            [0.008_316_15, -0.006_032_45, 0.997_716_3],
        ];
        for (from, to, expected) in [
            (Space::LinearRec709, Space::Acescg, rec709_to_ap1),
            (Space::Aces2065, Space::Acescg, ap0_to_ap1),
        ] {
            let matrix = Convert::between(from, to).0;
            for (row, expected) in matrix.iter().zip(expected) {
                for (value, expected) in row.iter().zip(expected) {
                    assert!((value - expected).abs() < 1.5e-4, "{value} for {expected}");
                }
            }
        }
    }

    #[test]
    fn white_stays_white_between_all_spaces() {
        for from in ALL {
            for to in ALL {
                let white = Convert::between(from, to).apply([1.0; 3]);
                assert!(
                    white.iter().all(|value| (value - 1.0).abs() < 1e-4),
                    "{from:?} {to:?} {white:?}"
                );
            }
        }
        let same = Convert::white_balance(6_504.0, Space::Acescg).apply([0.2, 0.5, 0.7]);
        assert!((same[0] - 0.2).abs() < 1e-5 && (same[2] - 0.7).abs() < 1e-5);
        let warm = Convert::white_balance(3_200.0, Space::Acescg).apply([1.0; 3]);
        assert!(warm[2] > 1.3 && warm[0] < 1.0, "{warm:?}");
    }
}
