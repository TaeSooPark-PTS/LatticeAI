//! Chooses which angle is seen: the one whose microphone hears its speaker best.

/// Steps per second of all inputs here.
pub const STEPS_PER_SECOND: f64 = 10.0;

const DEPTH_DB: f32 = 30.0;
const CUT_COST: f32 = 1.5;
const ABSENT: f32 = -100.0;
const WIDE_ALONE: f32 = 0.45;
const WIDE_TOGETHER: f32 = 1.1;
const TALKING: f32 = 0.6;

/// Rates each angle from 0 to 1 over time. `None` means that it has no picture there.
///
/// Levels count relative to the loudest speech of the same microphone, so a distant microphone is
/// not worse than a close one. The wide angle wins while nobody or more than one person talks.
pub fn rate(levels: &[Vec<Option<f32>>], wide: Option<usize>) -> Vec<Vec<f32>> {
    let mut scores: Vec<Vec<f32>> = levels
        .iter()
        .map(|levels| {
            let mut heard: Vec<f32> = levels.iter().flatten().copied().collect();
            heard.sort_by(f32::total_cmp);
            let loud = heard
                .get(heard.len() * 95 / 100)
                .copied()
                .unwrap_or_default();
            levels
                .iter()
                .map(|level| {
                    level.map_or(ABSENT, |level| {
                        (1.0 + (level - loud) / DEPTH_DB).clamp(0.0, 1.0)
                    })
                })
                .collect()
        })
        .collect();
    let Some(wide) = wide else {
        return scores;
    };
    for step in 0..scores[wide].len() {
        let talking = (0..scores.len())
            .filter(|angle| *angle != wide && scores[*angle][step] > TALKING)
            .count();
        if scores[wide][step] > ABSENT {
            scores[wide][step] = if talking > 1 {
                WIDE_TOGETHER
            } else {
                WIDE_ALONE
            };
        }
    }
    scores
}

/// Best angle for every step when no shot is shorter than `shortest` steps.
pub fn choose(scores: &[Vec<f32>], shortest: usize) -> Vec<usize> {
    let steps = scores.first().map_or(0, Vec::len);
    let shortest = shortest.clamp(1, steps.max(1));
    let angles = scores.len();
    // WHY: a state is an angle and how long it is on. The last age means "long enough to cut".
    let mut value = vec![vec![f32::NEG_INFINITY; shortest]; angles];
    let mut stayed = vec![vec![false; angles]; steps];
    let mut came_from = vec![0_usize; steps];
    let last = shortest - 1;
    for step in 0..steps {
        let source = (0..angles)
            .max_by(|a, b| value[*a][last].total_cmp(&value[*b][last]))
            .unwrap_or(0);
        came_from[step] = source;
        let entry = if step == 0 {
            0.0
        } else {
            value[source][last] - CUT_COST
        };
        for angle in 0..angles {
            let ages = &mut value[angle];
            let stay = ages[last];
            for age in (1..shortest).rev() {
                ages[age] = ages[age - 1];
            }
            let arrive = if shortest > 1 { ages[last] } else { entry };
            stayed[step][angle] = stay >= arrive;
            if shortest > 1 {
                ages[0] = entry;
            }
            ages[last] = stay.max(arrive);
            ages.iter_mut()
                .for_each(|value| *value += scores[angle][step]);
        }
    }
    let mut chosen = vec![0; steps];
    let (mut angle, mut age) = (0..angles)
        .flat_map(|angle| (0..shortest).map(move |age| (angle, age)))
        .max_by(|a, b| {
            let short = |(_, age): &(usize, usize)| *age < last;
            short(b)
                .cmp(&short(a))
                .then(value[a.0][a.1].total_cmp(&value[b.0][b.1]))
        })
        .unwrap_or((0, 0));
    for step in (0..steps).rev() {
        chosen[step] = angle;
        if age == last && stayed[step][angle] {
            continue;
        }
        if age > 0 {
            age -= 1;
        } else {
            angle = came_from[step];
            age = last;
        }
    }
    chosen
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runs(chosen: &[usize]) -> Vec<(usize, usize)> {
        chosen
            .chunk_by(|a, b| a == b)
            .map(|run| (run[0], run.len()))
            .collect()
    }

    #[test]
    fn follows_the_speaker_and_ignores_short_words() {
        let mut levels = vec![vec![None; 200]; 2];
        for (speaker, level) in levels.iter_mut().enumerate() {
            let quiet = if speaker == 0 { 100..200 } else { 0..100 };
            level.fill(Some(-20.0));
            level[quiet].fill(Some(-32.0));
        }
        levels[1][40..45].fill(Some(-20.0));
        levels[0][40..45].fill(Some(-32.0));
        assert_eq!(
            runs(&choose(&rate(&levels, None), 20)),
            [(0, 100), (1, 100)]
        );
    }

    #[test]
    fn no_shot_is_too_short_whatever_the_scores() {
        let mut state = 5_u64;
        for shortest in [1, 2, 7, 25] {
            let scores: Vec<Vec<f32>> = (0..3)
                .map(|_| {
                    (0..400)
                        .map(|_| {
                            state = state
                                .wrapping_mul(6_364_136_223_846_793_005)
                                .wrapping_add(1);
                            ((state >> 60) as f32) / 2.0
                        })
                        .collect()
                })
                .collect();
            let chosen = choose(&scores, shortest);
            assert_eq!(chosen.len(), 400);
            assert!(runs(&chosen).len() > 3);
            assert!(runs(&chosen).iter().all(|(_, length)| *length >= shortest));
        }
    }

    #[test]
    fn the_wide_angle_shows_silence_and_crosstalk_and_absent_angles_never_win() {
        let mut levels = vec![vec![Some(-60.0); 300]; 3];
        levels[0][0..100].fill(Some(-20.0));
        levels[1][0..60].fill(None);
        for angle in &mut levels[..2] {
            angle[200..300].fill(Some(-20.0));
        }
        let chosen = choose(&rate(&levels, Some(2)), 10);
        assert_eq!(runs(&chosen), [(0, 100), (2, 200)]);
        levels[0][0..60].fill(None);
        let chosen = choose(&rate(&levels, None), 10);
        assert!(chosen[..60].iter().all(|angle| *angle == 2));
    }
}
