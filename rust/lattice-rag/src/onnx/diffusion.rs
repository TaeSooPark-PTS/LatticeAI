use lattice_harness_api::{HarnessError, HarnessResult};

use super::media_config::GenerationConfig;

#[derive(Debug, Clone, PartialEq)]
pub struct EulerSchedule {
    pub timesteps: Vec<u32>,
    pub sigmas: Vec<f32>,
}

impl EulerSchedule {
    pub fn new(config: &GenerationConfig, steps: u32) -> HarnessResult<Self> {
        if steps == 0 || steps > config.train_timesteps {
            return Err(HarnessError::invalid(format!(
                "steps must be in 1..={}",
                config.train_timesteps
            )));
        }
        let train = config.train_timesteps as usize;
        let start = f64::from(config.beta_start).sqrt();
        let end = f64::from(config.beta_end).sqrt();
        let mut cumulative = Vec::with_capacity(train);
        let mut product = 1.0_f64;
        for index in 0..train {
            let fraction = index as f64 / (train - 1) as f64;
            let root = start + (end - start) * fraction;
            product *= 1.0 - root * root;
            cumulative.push(product);
        }
        let ratio = f64::from(config.train_timesteps) / f64::from(steps);
        let mut timesteps = Vec::with_capacity(steps as usize);
        let mut sigmas = Vec::with_capacity(steps as usize + 1);
        for step in 0..steps {
            let raw = (f64::from(config.train_timesteps) - f64::from(step) * ratio).round() - 1.0;
            let timestep = raw.clamp(0.0, f64::from(config.train_timesteps - 1)) as u32;
            let alpha = cumulative[timestep as usize];
            timesteps.push(timestep);
            sigmas.push(((1.0 - alpha) / alpha).sqrt() as f32);
        }
        sigmas.push(0.0);
        Ok(Self { timesteps, sigmas })
    }

    pub fn init_noise_sigma(&self) -> f32 {
        let first = self.sigmas.first().copied().unwrap_or(0.0);
        (first * first + 1.0).sqrt()
    }

    pub fn input_scale(&self, step: usize) -> f32 {
        let sigma = self.sigmas.get(step).copied().unwrap_or(0.0);
        1.0 / (sigma * sigma + 1.0).sqrt()
    }

    pub fn step(&self, step: usize, latents: &mut [f32], noise: &[f32]) {
        let sigma = self.sigmas.get(step).copied().unwrap_or(0.0);
        let next = self.sigmas.get(step + 1).copied().unwrap_or(0.0);
        let delta = next - sigma;
        for (latent, eps) in latents.iter_mut().zip(noise) {
            *latent += eps * delta;
        }
    }
}

pub struct SeededNormal {
    state: u64,
    spare: Option<f32>,
}

impl SeededNormal {
    pub fn new(seed: u64) -> Self {
        Self {
            state: seed,
            spare: None,
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut mixed = self.state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        mixed ^ (mixed >> 31)
    }

    fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1_u64 << 53) as f64
    }

    pub fn sample(&mut self) -> f32 {
        if let Some(spare) = self.spare.take() {
            return spare;
        }
        let radius = (-2.0 * self.uniform().ln()).sqrt();
        let angle = std::f64::consts::TAU * self.uniform();
        self.spare = Some((radius * angle.sin()) as f32);
        (radius * angle.cos()) as f32
    }

    pub fn fill(&mut self, count: usize, scale: f32) -> Vec<f32> {
        (0..count).map(|_| self.sample() * scale).collect()
    }
}

pub fn guide(noise: &[f32], scale: f32) -> Vec<f32> {
    let half = noise.len() / 2;
    let (unconditional, conditional) = noise.split_at(half);
    unconditional
        .iter()
        .zip(conditional)
        .map(|(uncond, cond)| uncond + scale * (cond - uncond))
        .collect()
}

pub fn to_rgb8(sample: &[f32], width: u32, height: u32) -> HarnessResult<Vec<u8>> {
    let plane = (width as usize) * (height as usize);
    if sample.len() != plane * 3 {
        return Err(HarnessError::ModelOutput {
            detail: format!(
                "decoder returned {} values for a {width}x{height} RGB image",
                sample.len()
            ),
        });
    }
    let mut out = vec![0_u8; plane * 3];
    for pixel in 0..plane {
        for channel in 0..3 {
            let value = sample[channel * plane + pixel];
            if !value.is_finite() {
                return Err(HarnessError::ModelOutput {
                    detail: "image decoder produced non-finite pixels".into(),
                });
            }
            let scaled = ((value / 2.0 + 0.5).clamp(0.0, 1.0) * 255.0).round();
            out[pixel * 3 + channel] = scaled as u8;
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_one_step_trailing_schedule_starts_at_the_last_timestep() {
        let config = GenerationConfig::default();
        let schedule = EulerSchedule::new(&config, 1).expect("schedule");
        assert_eq!(schedule.timesteps, vec![999]);
        assert_eq!(schedule.sigmas.len(), 2);
        assert!(schedule.sigmas[0] > 10.0 && schedule.sigmas[0] < 20.0);
        assert_eq!(schedule.sigmas[1], 0.0);
        assert!(schedule.init_noise_sigma() > schedule.sigmas[0]);
        let four = EulerSchedule::new(&config, 4).expect("four");
        assert_eq!(four.timesteps, vec![999, 749, 499, 249]);
        assert!(four.sigmas.windows(2).all(|pair| pair[0] > pair[1]));
        assert!(EulerSchedule::new(&config, 0).is_err());
    }

    #[test]
    fn the_final_euler_step_lands_on_the_predicted_clean_sample() {
        let config = GenerationConfig::default();
        let schedule = EulerSchedule::new(&config, 1).expect("schedule");
        let sigma = schedule.sigmas[0];
        let mut latents = vec![sigma * 2.0, -sigma];
        schedule.step(0, &mut latents, &[2.0, -1.0]);
        assert!(latents.iter().all(|value| value.abs() < 1e-3));
        assert!((schedule.input_scale(0) - 1.0 / (sigma * sigma + 1.0).sqrt()).abs() < 1e-6);
    }

    #[test]
    fn seeded_noise_is_reproducible_and_roughly_standard() {
        let first = SeededNormal::new(42).fill(4_000, 1.0);
        let second = SeededNormal::new(42).fill(4_000, 1.0);
        assert_eq!(first, second);
        assert_ne!(first, SeededNormal::new(43).fill(4_000, 1.0));
        let mean = first.iter().sum::<f32>() / first.len() as f32;
        let variance = first
            .iter()
            .map(|value| (value - mean).powi(2))
            .sum::<f32>()
            / first.len() as f32;
        assert!(mean.abs() < 0.1, "mean {mean}");
        assert!((variance - 1.0).abs() < 0.15, "variance {variance}");
    }

    #[test]
    fn guidance_and_pixel_conversion_follow_the_formula() {
        assert_eq!(guide(&[1.0, 2.0, 3.0, 6.0], 2.0), vec![5.0, 10.0]);
        let rgb = to_rgb8(&[-1.0, 1.0, 0.0, 0.0, 1.0, -1.0], 2, 1).expect("rgb");
        assert_eq!(rgb, vec![0, 128, 255, 255, 128, 0]);
        assert!(to_rgb8(&[0.0; 5], 2, 1).is_err());
        assert!(to_rgb8(&[f32::NAN; 3], 1, 1).is_err());
    }
}
