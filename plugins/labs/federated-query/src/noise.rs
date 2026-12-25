//! Exact discrete Laplace noise. It uses whole numbers only, because the gaps between floating
//! point numbers can give away the value that the noise should hide.
//!
//! The method is algorithm 2 of Canonne, Kamath and Steinke, "The Discrete Gaussian for
//! Differential Privacy" (2020).

/// Where random bits come from.
pub trait Bits {
    /// The next 64 bits, or an error when the system has none.
    fn next(&mut self) -> Result<u64, String>;
}

/// Bits of the operating system.
#[derive(Debug, Default, Clone, Copy)]
pub struct System;

impl Bits for System {
    fn next(&mut self) -> Result<u64, String> {
        let mut bytes = [0; 8];
        getrandom::fill(&mut bytes).map_err(|error| error.to_string())?;
        Ok(u64::from_le_bytes(bytes))
    }
}

fn below(limit: u64, bits: &mut dyn Bits) -> Result<u64, String> {
    // WHY: the last, incomplete part of the range would make small numbers more likely.
    let fair = u64::MAX - u64::MAX % limit;
    loop {
        let value = bits.next()?;
        if value < fair {
            return Ok(value % limit);
        }
    }
}

/// True with probability exp(-top / bottom), for `top <= bottom`.
fn small_decay(top: u64, bottom: u64, bits: &mut dyn Bits) -> Result<bool, String> {
    let mut round = 1;
    loop {
        // WHY: a chance of top / (bottom * round) as two independent ones, which cannot overflow.
        if below(bottom, bits)? >= top || below(round, bits)? != 0 {
            return Ok(round % 2 == 1);
        }
        round += 1;
    }
}

/// Draws a whole number with probability proportional to exp(-|number| * top / bottom).
pub fn laplace(top: u32, bottom: u64, bits: &mut dyn Bits) -> Result<i64, String> {
    if top == 0 || bottom == 0 {
        return Err("the noise needs a size".into());
    }
    let top = u64::from(top);
    loop {
        let rest = below(bottom, bits)?;
        if !small_decay(rest, bottom, bits)? {
            continue;
        }
        let mut whole = 0_u64;
        while small_decay(1, 1, bits)? {
            whole += 1;
        }
        let size = whole
            .checked_mul(bottom)
            .and_then(|steps| steps.checked_add(rest))
            .ok_or("the noise is too large")?
            / top;
        let negative = bits.next()? & 1 == 1;
        if negative && size == 0 {
            continue;
        }
        let size = i64::try_from(size).map_err(|error| error.to_string())?;
        return Ok(if negative { -size } else { size });
    }
}

/// Distance from the true number that 95 of 100 answers keep.
pub fn usual_error(top: u32, bottom: u64) -> u64 {
    let rate = f64::from(top) / bottom as f64;
    let decay = (-rate).exp();
    (((0.05 * (1.0 + decay) / 2.0).ln() / -rate) - 1.0)
        .ceil()
        .max(0.0) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_noise_has_the_promised_shape() -> Result<(), String> {
        for (top, bottom) in [(500, 1_000), (1_000, 1_000), (300, 2_000)] {
            let draws = 60_000;
            let mut seen = std::collections::BTreeMap::new();
            for _ in 0..draws {
                *seen
                    .entry(laplace(top, bottom, &mut System)?)
                    .or_insert(0_u32) += 1;
            }
            let decay = (-f64::from(top) / bottom as f64).exp();
            for value in -3_i64..=3 {
                let expected =
                    (1.0 - decay) / (1.0 + decay) * decay.powi(value.unsigned_abs() as i32);
                let found = f64::from(*seen.get(&value).unwrap_or(&0)) / f64::from(draws);
                let spread = (expected * (1.0 - expected) / f64::from(draws)).sqrt();
                assert!(
                    (found - expected).abs() < 5.0 * spread,
                    "{top}/{bottom} {value}: {found} instead of {expected}"
                );
            }
            let limit = usual_error(top, bottom);
            let far: u32 = seen
                .iter()
                .filter(|(value, _)| value.unsigned_abs() > limit)
                .map(|(_, count)| count)
                .sum();
            assert!(f64::from(far) / f64::from(draws) < 0.053, "{limit} {far}");
        }
        assert!(laplace(0, 1, &mut System).is_err());
        Ok(())
    }
}
