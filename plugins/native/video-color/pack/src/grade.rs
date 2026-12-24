//! One look: everything that happens to a color between input and output.

use lattice_pack_sdk::{PackError, PackResult};
use libm::{exp2f, powf};
use serde::Deserialize;

use crate::color::{Convert, Rgb, Space};
use crate::cube::Cube;

/// Where ACEScct puts 18 percent gray. Contrast turns around it.
const PIVOT: f32 = 0.413_588_4;
const LUMA: Rgb = [0.2126, 0.7152, 0.0722];

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ToneMap {
    #[default]
    None,
    /// The curve that Stephen Hill fitted to the ACES 1.0 output for Rec.709 at 100 nits.
    AcesFit,
}

/// How a LUT file is used.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LutUse {
    /// Space that the LUT expects. It is the input space when nothing is given.
    pub input: Option<Space>,
    /// Space that the LUT produces. It is the output space when nothing is given.
    pub output: Option<Space>,
    pub strength: f32,
}

impl Default for LutUse {
    fn default() -> Self {
        Self {
            input: None,
            output: None,
            strength: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub input: Space,
    pub output: Space,
    /// In stops.
    pub exposure: f32,
    /// Color temperature of the light in the scene.
    pub temperature: f64,
    /// Positive is magenta, negative is green.
    pub tint: f32,
    pub contrast: f32,
    pub slope: Rgb,
    pub offset: Rgb,
    pub power: Rgb,
    pub saturation: f32,
    pub lut: LutUse,
    pub tone_map: ToneMap,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            input: Space::Rec709,
            output: Space::Rec709,
            exposure: 0.0,
            temperature: 6_504.0,
            tint: 0.0,
            contrast: 1.0,
            slope: [1.0; 3],
            offset: [0.0; 3],
            power: [1.0; 3],
            saturation: 1.0,
            lut: LutUse::default(),
            tone_map: ToneMap::None,
        }
    }
}

/// A look that is ready to use.
#[derive(Debug)]
pub struct Grade {
    settings: Settings,
    to_work: Convert,
    balance: Option<Convert>,
    gain: Rgb,
    has_look: bool,
    lut: Option<Look>,
    to_rec709: Convert,
    from_rec709: Convert,
    to_output: Convert,
    /// Nothing changes at all, so code values can pass as they are.
    is_same: bool,
}

#[derive(Debug)]
struct Look {
    cube: Cube,
    input: Space,
    output: Space,
    to_input: Convert,
    from_output: Convert,
    strength: f32,
}

impl Grade {
    pub fn new(settings: Settings, cube: Option<Cube>) -> PackResult<Self> {
        if settings.power.iter().any(|power| *power <= 0.0) {
            return Err(PackError::invalid("must be above 0").at("/grade/power"));
        }
        let work = Space::Acescg;
        let neutral = Settings {
            input: settings.input,
            output: settings.output,
            lut: settings.lut,
            ..Settings::default()
        };
        let lut = cube.map(|cube| {
            let input = settings.lut.input.unwrap_or(settings.input);
            let output = settings.lut.output.unwrap_or(settings.output);
            Look {
                cube,
                input,
                output,
                to_input: Convert::between(work, input),
                from_output: Convert::between(output, work),
                strength: settings.lut.strength,
            }
        });
        let light = exp2f(settings.exposure);
        let has_look = settings.contrast != 1.0
            || settings.slope != [1.0; 3]
            || settings.offset != [0.0; 3]
            || settings.power != [1.0; 3]
            || settings.saturation != 1.0;
        Ok(Self {
            to_work: Convert::between(settings.input, work),
            balance: (settings.temperature != neutral.temperature)
                .then(|| Convert::white_balance(settings.temperature, work)),
            gain: [light, light * exp2f(-settings.tint), light],
            has_look,
            to_rec709: Convert::between(work, Space::LinearRec709),
            from_rec709: Convert::between(Space::LinearRec709, work),
            to_output: Convert::between(work, settings.output),
            is_same: lut.is_none() && settings.input == settings.output && settings == neutral,
            lut,
            settings,
        })
    }

    /// Code values of the input space to code values of the output space.
    pub fn apply(&self, color: Rgb) -> Rgb {
        if self.is_same {
            return color;
        }
        let mut light = self
            .to_work
            .apply(color.map(|value| self.settings.input.decode(value)));
        if let Some(balance) = &self.balance {
            light = balance.apply(light);
        }
        for (light, gain) in light.iter_mut().zip(self.gain) {
            *light *= gain;
        }
        if self.has_look {
            light = self.look(light);
        }
        if let Some(look) = &self.lut {
            let coded = look
                .to_input
                .apply(light)
                .map(|value| look.input.encode(value));
            let looked = look
                .cube
                .apply(coded)
                .map(|value| look.output.decode(value));
            let looked = look.from_output.apply(looked);
            for (light, looked) in light.iter_mut().zip(looked) {
                *light += (looked - *light) * look.strength;
            }
        }
        if self.settings.tone_map == ToneMap::AcesFit {
            light = self
                .from_rec709
                .apply(aces_fit(self.to_rec709.apply(light)));
        }
        self.to_output
            .apply(light)
            .map(|value| self.settings.output.encode(value))
    }

    /// Contrast, then slope, offset, power and saturation of the ASC CDL, in ACEScct.
    fn look(&self, light: Rgb) -> Rgb {
        let settings = &self.settings;
        let mut color = light.map(|value| Space::Acescct.encode(value));
        for (channel, value) in color.iter_mut().enumerate() {
            let turned = PIVOT + (*value - PIVOT) * settings.contrast;
            let shifted = turned * settings.slope[channel] + settings.offset[channel];
            *value = if shifted > 0.0 {
                powf(shifted, settings.power[channel])
            } else {
                shifted
            };
        }
        let luma: f32 = color
            .iter()
            .zip(LUMA)
            .map(|(value, weight)| value * weight)
            .sum();
        color.map(|value| Space::Acescct.decode(luma + (value - luma) * settings.saturation))
    }
}

/// Linear Rec.709 light of a scene to linear Rec.709 light on a display.
fn aces_fit(light: Rgb) -> Rgb {
    const INPUT: [Rgb; 3] = [
        [0.597_19, 0.354_58, 0.048_23],
        [0.076_00, 0.908_34, 0.015_66],
        [0.028_40, 0.133_83, 0.837_77],
    ];
    const OUTPUT: [Rgb; 3] = [
        [1.604_75, -0.531_08, -0.073_67],
        [-0.102_08, 1.108_13, -0.006_05],
        [-0.003_27, -0.072_76, 1.076_02],
    ];
    let times =
        |matrix: [Rgb; 3], v: Rgb| matrix.map(|row| row[0] * v[0] + row[1] * v[1] + row[2] * v[2]);
    let curved = times(INPUT, light).map(|value| {
        let value = value.max(0.0);
        (value * (value + 0.024_578_6) - 0.000_090_537)
            / (value * (0.983_729 * value + 0.432_951) + 0.238_081)
    });
    times(OUTPUT, curved).map(|value| value.clamp(0.0, 1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: Rgb, b: Rgb, limit: f32) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() <= limit)
    }

    #[test]
    fn one_stop_doubles_the_light() -> PackResult<()> {
        let settings = Settings {
            input: Space::LinearRec709,
            output: Space::LinearRec709,
            exposure: 1.0,
            ..Settings::default()
        };
        let color = Grade::new(settings, None)?.apply([0.1, 0.2, 0.05]);
        assert!(close(color, [0.2, 0.4, 0.1], 1e-5), "{color:?}");
        Ok(())
    }

    #[test]
    fn cdl_and_contrast_work_on_log_values() -> PackResult<()> {
        let settings = Settings {
            input: Space::Acescct,
            output: Space::Acescct,
            slope: [1.1, 1.0, 0.9],
            offset: [0.0, 0.02, -0.02],
            power: [1.0, 1.2, 0.8],
            saturation: 0.0,
            ..Settings::default()
        };
        let color = [0.5, 0.4, 0.3];
        let gray = 0.2126 * 0.55 + 0.7152 * 0.42_f32.powf(1.2) + 0.0722 * 0.25_f32.powf(0.8);
        let graded = Grade::new(settings, None)?.apply(color);
        assert!(close(graded, [gray; 3], 2e-5), "{graded:?} {gray}");
        let settings = Settings {
            input: Space::LinearRec709,
            output: Space::LinearRec709,
            contrast: 1.7,
            ..Settings::default()
        };
        let gray = Grade::new(settings, None)?.apply([0.18; 3]);
        assert!(close(gray, [0.18; 3], 1e-4), "{gray:?}");
        Ok(())
    }

    #[test]
    fn a_log_picture_becomes_a_display_picture() -> PackResult<()> {
        for input in [Space::Slog3, Space::Logc3, Space::Vlog, Space::Acescct] {
            let settings = Settings {
                input,
                tone_map: ToneMap::AcesFit,
                ..Settings::default()
            };
            let grade = Grade::new(settings, None)?;
            let gray = |light: f32| grade.apply([input.encode(light); 3]);
            let middle = gray(0.18);
            assert!(
                middle.iter().all(|value| (0.35..0.5).contains(value)),
                "{middle:?}"
            );
            assert!((middle[0] - middle[2]).abs() < 2e-3);
            assert!(gray(0.0)[0] < 0.03 && gray(16.0)[0] > 0.97);
        }
        Ok(())
    }

    #[test]
    fn a_lut_in_another_space_and_half_strength() -> PackResult<()> {
        let invert = || Cube::bake(2, |color| color.map(|value| 1.0 - value));
        let settings = |strength: f32| Settings {
            input: Space::LinearRec709,
            output: Space::LinearRec709,
            lut: LutUse {
                input: Some(Space::Srgb),
                output: Some(Space::Srgb),
                strength,
            },
            ..Settings::default()
        };
        let light = Space::Srgb.decode(0.3);
        let expected = Space::Srgb.decode(0.7);
        let full = Grade::new(settings(1.0), Some(invert()))?.apply([light; 3]);
        assert!(close(full, [expected; 3], 1e-4), "{full:?} {expected}");
        let half = Grade::new(settings(0.5), Some(invert()))?.apply([light; 3]);
        assert!(close(half, [(light + expected) / 2.0; 3], 1e-4));
        Ok(())
    }
}
