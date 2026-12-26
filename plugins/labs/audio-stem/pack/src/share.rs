//! Gives each part its share of the song.
//!
//! A network only says how loud a part is. Where it stands between left and right follows from all
//! moments together, and the best share is the one that fits both (a Wiener filter).

use rustfft::num_complex::Complex;

use crate::waves::{Wave, BINS, CHANNELS};

const LEAST: f64 = 1e-10;
/// The loudest value the filter works with. Larger songs are brought down and up again.
const LOUDEST: f64 = 10.0;

type Fine = Complex<f64>;

fn fine(wave: Wave) -> Fine {
    Fine::new(f64::from(wave.re), f64::from(wave.im))
}

/// How a part spreads over both channels: a table of two by two that is its own mirror image.
#[derive(Clone, Copy, Default)]
struct Place {
    left: f64,
    right: f64,
    both: Fine,
}

impl Place {
    fn add(&mut self, left: Fine, right: Fine) {
        self.left += left.norm_sqr();
        self.right += right.norm_sqr();
        self.both += left * right.conj();
    }

    fn scaled(self, by: f64) -> Self {
        Self {
            left: self.left * by,
            right: self.right * by,
            both: self.both * by,
        }
    }
}

/// Parts as frequencies. `loud` holds how loud each one is, in the same order as `song`. With
/// `rest`, one more part gets what no other took.
pub fn share(song: &[Wave], loud: &[Vec<f32>], rest: bool, refine: bool) -> Vec<Vec<Wave>> {
    let count = song.len() / (CHANNELS * BINS);
    let parts = loud.len() + usize::from(rest);
    let most = song.iter().map(|wave| f64::from(wave.norm()));
    let scale = (most.fold(0.0, f64::max) / LOUDEST).max(1.0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from);
    let width = BINS.div_ceil(threads);
    let mut out = vec![vec![Wave::default(); song.len()]; parts];
    let done: Vec<Vec<[Fine; 2]>> = std::thread::scope(|scope| {
        let work: Vec<_> = (0..BINS)
            .step_by(width)
            .map(|first| {
                scope.spawn(move || {
                    let bins = first..(first + width).min(BINS);
                    bins.map(|bin| one(song, loud, rest, refine, scale, bin, count))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let done = work.into_iter().flat_map(|part| match part.join() {
            Ok(part) => part,
            Err(broken) => std::panic::resume_unwind(broken),
        });
        done.collect()
    });
    for (bin, done) in done.iter().enumerate() {
        for (at, both) in done.iter().enumerate() {
            let (part, moment) = (at / count, at % count);
            for (channel, wave) in both.iter().enumerate() {
                out[part][(moment * CHANNELS + channel) * BINS + bin] =
                    Wave::new((wave.re * scale) as f32, (wave.im * scale) as f32);
            }
        }
    }
    out
}

/// All moments of one frequency, part after part.
fn one(
    song: &[Wave],
    loud: &[Vec<f32>],
    rest: bool,
    refine: bool,
    scale: f64,
    bin: usize,
    count: usize,
) -> Vec<[Fine; 2]> {
    let place = |moment: usize, channel: usize| (moment * CHANNELS + channel) * BINS + bin;
    let heard: Vec<[Fine; 2]> = (0..count)
        .map(|moment| [0, 1].map(|channel| fine(song[place(moment, channel)]) / scale))
        .collect();
    let mut parts = Vec::with_capacity((loud.len() + 1) * count);
    for loud in loud {
        for (moment, heard) in heard.iter().enumerate() {
            parts.push([0, 1].map(|channel| {
                let own = f64::from(loud[place(moment, channel)]) / scale;
                let size = heard[channel].norm();
                if size > 0.0 {
                    heard[channel] * (own / size)
                } else {
                    Fine::new(own, 0.0)
                }
            }));
        }
    }
    if rest {
        for (moment, heard) in heard.iter().enumerate() {
            let taken = (0..loud.len()).map(|part| parts[part * count + moment]);
            let left = taken.fold(*heard, |left, own| [left[0] - own[0], left[1] - own[1]]);
            parts.push(left);
        }
    }
    if !refine || count == 0 {
        return parts;
    }
    let power: Vec<f64> = parts
        .iter()
        .map(|both| (both[0].norm_sqr() + both[1].norm_sqr()) / 2.0)
        .collect();
    let places: Vec<Place> = parts
        .chunks_exact(count)
        .zip(power.chunks_exact(count))
        .map(|(own, power)| {
            let mut place = Place::default();
            own.iter().for_each(|both| place.add(both[0], both[1]));
            place.scaled(1.0 / (LEAST + power.iter().sum::<f64>()))
        })
        .collect();
    for (moment, heard) in heard.iter().enumerate() {
        let floor = LEAST.sqrt();
        let (mut left, mut right, mut both) = (floor, floor, Fine::default());
        for (part, place) in places.iter().enumerate() {
            let own = place.scaled(power[part * count + moment]);
            left += own.left;
            right += own.right;
            both += own.both;
        }
        let whole = left * right - both.norm_sqr();
        // WHY: what the song would be without the parts' common sound, once for all parts.
        let plain = [
            (heard[0] * right - both * heard[1]) / whole,
            (heard[1] * left - both.conj() * heard[0]) / whole,
        ];
        for (part, place) in places.iter().enumerate() {
            let at = part * count + moment;
            let power = power[at];
            parts[at] = [
                (plain[0] * place.left + place.both * plain[1]) * power,
                (place.both.conj() * plain[0] + plain[1] * place.right) * power,
            ];
        }
    }
    parts
}
