//! Lookup tables in the `.cube` format.

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};

use crate::color::Rgb;

pub const MAX_3D_SIZE: usize = 129;
const MAX_1D_SIZE: usize = 65_536;

/// One table for each channel, or one table for whole colors.
#[derive(Debug, Clone, PartialEq)]
pub enum Table {
    One(Vec<Rgb>),
    /// Size of an edge, and the colors with red changing fastest.
    Three(usize, Vec<Rgb>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cube {
    pub title: Option<String>,
    pub low: Rgb,
    pub high: Rgb,
    pub table: Table,
}

impl Cube {
    pub fn parse(text: &str) -> PackResult<Self> {
        let mut title = None;
        let (mut low, mut high) = ([0.0; 3], [1.0; 3]);
        let mut size: Option<(bool, usize)> = None;
        let mut colors: Vec<Rgb> = Vec::new();
        for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
            let line = line.trim();
            let problem = |reason: &str| {
                PackError::invalid(format!("line {} of the LUT {reason}", index + 1))
            };
            let mut words = line.split_whitespace();
            let Some(key) = words.next().filter(|word| !word.starts_with('#')) else {
                continue;
            };
            if key.starts_with(|first: char| first.is_ascii_digit() || "+-.".contains(first)) {
                let color = numbers(line).ok_or_else(|| problem("is not a color"))?;
                let (_, wanted) = size.ok_or_else(|| problem("comes before the size"))?;
                if colors.len() == wanted {
                    return Err(problem("is one color too many"));
                }
                colors.push(color);
                continue;
            }
            if !colors.is_empty() {
                return Err(problem("comes after the first color but is none"));
            }
            let rest = line[key.len()..].trim();
            match key {
                "TITLE" => title = Some(rest.trim_matches('"').to_string()),
                "DOMAIN_MIN" => low = numbers(rest).ok_or_else(|| problem("is wrong"))?,
                "DOMAIN_MAX" => high = numbers(rest).ok_or_else(|| problem("is wrong"))?,
                "LUT_1D_INPUT_RANGE" | "LUT_3D_INPUT_RANGE" => {
                    let range: Vec<f32> = rest
                        .split_whitespace()
                        .map(str::parse)
                        .collect::<Result<_, _>>()
                        .map_err(|_| problem("is wrong"))?;
                    let [from, to] = range[..] else {
                        return Err(problem("is wrong"));
                    };
                    (low, high) = ([from; 3], [to; 3]);
                }
                "LUT_1D_SIZE" | "LUT_3D_SIZE" => {
                    if size.is_some() {
                        return Err(PackError::unsupported(
                            "a LUT with a 1D and a 3D table is not supported",
                        ));
                    }
                    let cube = key == "LUT_3D_SIZE";
                    let limit = if cube { MAX_3D_SIZE } else { MAX_1D_SIZE };
                    let edge: usize = rest.parse().map_err(|_| problem("has no size"))?;
                    if edge < 2 {
                        return Err(problem("has a size below 2"));
                    }
                    if edge > limit {
                        return Err(PackError::new(
                            ErrorCode::LimitExceeded,
                            format!("the LUT has size {edge}; the limit is {limit}"),
                        ));
                    }
                    size = Some((cube, if cube { edge.pow(3) } else { edge }));
                }
                _ => return Err(problem("has an unknown keyword")),
            }
        }
        let Some((cube, wanted)) = size else {
            return Err(PackError::invalid("the LUT has no size"));
        };
        if colors.len() != wanted {
            return Err(PackError::invalid(format!(
                "the LUT has {} colors but needs {wanted}",
                colors.len()
            )));
        }
        if low.iter().zip(&high).any(|(low, high)| low >= high) {
            return Err(PackError::invalid("the domain of the LUT is empty"));
        }
        let table = if cube {
            Table::Three((wanted as f64).cbrt().round() as usize, colors)
        } else {
            Table::One(colors)
        };
        Ok(Self {
            title,
            low,
            high,
            table,
        })
    }

    /// Fills a 3D table with the results of `color` for inputs from 0 to 1.
    pub fn bake(size: usize, color: impl Fn(Rgb) -> Rgb) -> Self {
        let step = |index: usize| index as f32 / (size - 1) as f32;
        let mut colors = Vec::with_capacity(size.pow(3));
        for blue in 0..size {
            for green in 0..size {
                for red in 0..size {
                    colors.push(color([step(red), step(green), step(blue)]));
                }
            }
        }
        Self {
            title: None,
            low: [0.0; 3],
            high: [1.0; 3],
            table: Table::Three(size, colors),
        }
    }

    pub fn write(&self) -> String {
        let (name, size, colors) = match &self.table {
            Table::One(colors) => ("LUT_1D_SIZE", colors.len(), colors),
            Table::Three(size, colors) => ("LUT_3D_SIZE", *size, colors),
        };
        let line = |color: &Rgb| format!("{:.6} {:.6} {:.6}\n", color[0], color[1], color[2]);
        let mut text = String::with_capacity(colors.len() * 27 + 200);
        if let Some(title) = &self.title {
            text += &format!("TITLE \"{}\"\n", title.replace(['"', '\n', '\r'], " "));
        }
        text += &format!(
            "{name} {size}\nDOMAIN_MIN {}DOMAIN_MAX {}",
            line(&self.low),
            line(&self.high)
        );
        colors.iter().for_each(|color| text += &line(color));
        text
    }

    /// Looks a color up. Between the entries it interpolates, in tetrahedra for 3D tables.
    #[inline]
    pub fn apply(&self, color: Rgb) -> Rgb {
        let place: Rgb = std::array::from_fn(|channel| {
            let (low, high) = (self.low[channel], self.high[channel]);
            let part = (color[channel] - low) / (high - low);
            if part.is_nan() {
                0.0
            } else {
                part.clamp(0.0, 1.0)
            }
        });
        match &self.table {
            Table::One(colors) => std::array::from_fn(|channel| {
                let at = place[channel] * (colors.len() - 1) as f32;
                let index = (at as usize).min(colors.len() - 2);
                let (a, b) = (colors[index][channel], colors[index + 1][channel]);
                a + (b - a) * (at - index as f32)
            }),
            Table::Three(size, colors) => tetrahedral(*size, colors, place),
        }
    }
}

fn tetrahedral(size: usize, colors: &[Rgb], place: Rgb) -> Rgb {
    let scaled = place.map(|part| part * (size - 1) as f32);
    let index = scaled.map(|value| (value as usize).min(size - 2));
    let part: Rgb = std::array::from_fn(|channel| scaled[channel] - index[channel] as f32);
    let strides = [1, size, size * size];
    let mut order = [0, 1, 2];
    order.sort_by(|a, b| part[*b].total_cmp(&part[*a]));
    let mut at = index[0] + index[1] * strides[1] + index[2] * strides[2];
    let mut result = colors[at].map(|value| value * (1.0 - part[order[0]]));
    for (step, &channel) in order.iter().enumerate() {
        at += strides[channel];
        let next = order.get(step + 1).map_or(0.0, |channel| part[*channel]);
        let weight = part[channel] - next;
        for (result, value) in result.iter_mut().zip(colors[at]) {
            *result += weight * value;
        }
    }
    result
}

fn numbers(text: &str) -> Option<Rgb> {
    let mut words = text.split_whitespace().map(str::parse::<f32>);
    let color = [
        words.next()?.ok()?,
        words.next()?.ok()?,
        words.next()?.ok()?,
    ];
    (words.next().is_none() && color.iter().all(|value| value.is_finite())).then_some(color)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_linear_table_changes_nothing() {
        let same = Cube::bake(17, |color| color);
        let mut worst = 0.0_f32;
        for index in 0..20_000_u32 {
            let part = |k: u32| (index.wrapping_mul(k) % 10_007) as f32 / 10_006.0;
            let color = [part(7_919), part(104_729), part(1_299_709)];
            for (a, b) in same.apply(color).iter().zip(color) {
                worst = worst.max((a - b).abs());
            }
        }
        assert!(worst < 1e-6, "{worst}");
        assert_eq!(same.apply([-1.0, f32::NAN, 7.0]), [0.0, 0.0, 1.0]);
    }

    #[test]
    fn a_table_survives_writing_and_reading() -> PackResult<()> {
        let mut cube = Cube::bake(5, |[r, g, b]| [r * g, b * 0.5, 1.0 - r]);
        cube.title = Some("look".into());
        let back = Cube::parse(&cube.write())?;
        assert_eq!(back.title.as_deref(), Some("look"));
        for color in [[0.1, 0.9, 0.4], [1.0, 1.0, 1.0], [0.33, 0.0, 0.77]] {
            for (a, b) in back.apply(color).iter().zip(cube.apply(color)) {
                assert!((a - b).abs() < 2e-6);
            }
        }
        Ok(())
    }

    #[test]
    fn reads_1d_tables_and_other_domains() -> PackResult<()> {
        let text = "# made by hand\r\nLUT_1D_SIZE 3\r\nLUT_1D_INPUT_RANGE -1 1\r\n0 0 0\r\n0.5 .25 1\r\n1 1 1e0\r\n";
        let lut = Cube::parse(text)?;
        assert_eq!(lut.apply([0.0, 0.5, -0.5]), [0.5, 0.625, 0.5]);
        Ok(())
    }

    #[test]
    fn names_the_broken_line() {
        for (text, message) in [
            ("LUT_3D_SIZE 2\n0 0 0\n", "has 1 colors but needs 8"),
            ("0 0 0\n", "line 1"),
            ("LUT_1D_SIZE 2\n0 0 0\n1 nan 1\n", "line 3"),
            ("LUT_1D_SIZE 2\n0 0 0\n1 1 1\n1 1 1\n", "line 4"),
            ("LUT_3D_SIZE 1\n", "line 1"),
            ("LUT_3D_SIZE 4000\n", "limit"),
            ("HELLO\n", "unknown keyword"),
            ("", "no size"),
        ] {
            let error = Cube::parse(text).err().map(|error| error.message);
            assert!(
                error
                    .as_deref()
                    .is_some_and(|error| error.contains(message)),
                "{error:?}"
            );
        }
    }
}
