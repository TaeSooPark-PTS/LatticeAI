//! Takes steady noise away without a model.

use rustfft::num_complex::Complex;

/// How much of the last frame's speech is believed when frames come every `USUAL_HOP` seconds.
const MEMORY: f32 = 0.93;
const USUAL_HOP: f32 = 0.016;

/// Mean noise power of every band, from the quietest moments of a recording.
pub fn floor(frames: &[Vec<Complex<f32>>]) -> Vec<f32> {
    let bins = frames.first().map_or(0, Vec::len);
    (0..bins)
        .map(|bin| {
            let mut power: Vec<f32> = Vec::with_capacity(frames.len());
            let mut smooth = frames[0][bin].norm_sqr();
            for frame in frames {
                smooth = 0.8 * smooth + 0.2 * frame[bin].norm_sqr();
                power.push(smooth);
            }
            power.sort_by(f32::total_cmp);
            // WHY: the quietest tenth of a smoothed noise lies about a third below its mean.
            power[(power.len() - 1) / 10] * 1.5
        })
        .collect()
}

/// Lowers every band where noise is louder than speech. `least` is the smallest factor.
///
/// `hop` is the time between two frames in seconds. What was heard before counts equally long at
/// every rate.
pub fn reduce(frames: &mut [Vec<Complex<f32>>], floor: &[f32], least: f32, hop: f32) {
    let kept = MEMORY.powf(hop / USUAL_HOP);
    let mut before = vec![0.0_f32; floor.len()];
    for frame in frames {
        for ((value, noise), before) in frame.iter_mut().zip(floor).zip(&mut before) {
            let noise = noise.max(1e-12);
            let now = value.norm_sqr() / noise;
            let speech = kept * *before + (1.0 - kept) * (now - 1.0).max(0.0);
            let first = speech / (1.0 + speech);
            // WHY: the first guess lags one piece behind, which would swallow the start of words.
            let speech = first * first * now;
            let gain = (speech / (1.0 + speech)).max(least);
            *before = gain * gain * now;
            *value *= gain;
        }
    }
}
