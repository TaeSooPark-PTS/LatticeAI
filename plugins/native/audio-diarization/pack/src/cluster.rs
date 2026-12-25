//! Puts pieces of the same voice together.

/// Most groups that are compared with each other at once.
const BLOCK: usize = 2_000;
/// A group of fewer pieces is a cough or two people at once rather than one more person, as long
/// as somebody else spoke for longer.
const FEW: usize = 3;

/// Sums of vectors of length one. The mean likeness of two groups follows from their sums alone.
#[derive(Debug, Clone)]
struct Group {
    sum: Vec<f32>,
    size: f32,
    members: Vec<usize>,
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

/// Scales a vector to length one. A vector without a direction gives nothing.
pub fn unit(vector: &[f32]) -> Option<Vec<f32>> {
    let length = dot(vector, vector).sqrt();
    (length.is_finite() && length > 1e-6)
        .then(|| vector.iter().map(|value| value / length).collect())
}

fn alike(a: &Group, b: &Group) -> f32 {
    dot(&a.sum, &b.sum) / (a.size * b.size)
}

/// Joins the two most alike groups until none are alike enough, or until `wanted` are left.
fn join(groups: Vec<Group>, threshold: f32, wanted: Option<usize>) -> Vec<Group> {
    let mut groups: Vec<Option<Group>> = groups.into_iter().map(Some).collect();
    let count = groups.len();
    let mut table = vec![f32::MIN; count * count];
    for a in 0..count {
        for b in a + 1..count {
            if let (Some(one), Some(other)) = (&groups[a], &groups[b]) {
                let value = alike(one, other);
                table[a * count + b] = value;
                table[b * count + a] = value;
            }
        }
    }
    let best = |table: &[f32], row: usize| {
        let row = &table[row * count..(row + 1) * count];
        let found = row.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
        found.map_or((0, f32::MIN), |(place, value)| (place, *value))
    };
    let mut nearest: Vec<(usize, f32)> = (0..count).map(|row| best(&table, row)).collect();
    let mut left = count;
    while left > wanted.unwrap_or(1).max(1) {
        let found = nearest
            .iter()
            .enumerate()
            .max_by(|a, b| a.1 .1.total_cmp(&b.1 .1));
        let Some((a, &(b, value))) = found else {
            break;
        };
        if value == f32::MIN || (wanted.is_none() && value < threshold) {
            break;
        }
        let Some(other) = groups[b].take() else {
            break;
        };
        if let Some(group) = &mut groups[a] {
            for (sum, value) in group.sum.iter_mut().zip(&other.sum) {
                *sum += value;
            }
            group.size += other.size;
            group.members.extend(other.members);
        }
        left -= 1;
        for row in 0..count {
            let value = match (&groups[a], &groups[row]) {
                (Some(one), Some(other)) if row != a => alike(one, other),
                _ => f32::MIN,
            };
            table[a * count + row] = value;
            table[row * count + a] = value;
            table[b * count + row] = f32::MIN;
            table[row * count + b] = f32::MIN;
        }
        nearest[b] = (0, f32::MIN);
        for row in 0..count {
            if row == a || nearest[row].0 == a || nearest[row].0 == b {
                nearest[row] = best(&table, row);
            } else if table[row * count + a] > nearest[row].1 {
                nearest[row] = (a, table[row * count + a]);
            }
        }
    }
    groups.into_iter().flatten().collect()
}

/// Gives the pieces of tiny groups to the voice that they are most like.
fn absorb(groups: Vec<Group>) -> Vec<Group> {
    let (mut large, small): (Vec<Group>, Vec<Group>) = groups
        .into_iter()
        .partition(|group| group.members.len() >= FEW);
    if large.is_empty() {
        return small;
    }
    for group in small {
        let near = large
            .iter_mut()
            .max_by(|a, b| alike(a, &group).total_cmp(&alike(b, &group)));
        if let Some(near) = near {
            near.members.extend(group.members);
        }
    }
    large
}

/// Gives every vector the number of its voice, counted in the order they appear.
pub fn cluster(vectors: &[Vec<f32>], threshold: f32, wanted: Option<usize>) -> Vec<usize> {
    let mut groups: Vec<Group> = vectors
        .iter()
        .enumerate()
        .map(|(place, vector)| Group {
            sum: vector.clone(),
            size: 1.0,
            members: vec![place],
        })
        .collect();
    while groups.len() > BLOCK {
        let before = groups.len();
        // WHY: long recordings are joined in parts first, but only where voices are clearly alike.
        let strict = (threshold + 1.0) / 2.0;
        groups = groups
            .chunks(BLOCK)
            .flat_map(|part| join(part.to_vec(), strict, None))
            .collect();
        if groups.len() * 10 > before * 9 {
            groups = groups
                .chunks(2)
                .flat_map(|pair| join(pair.to_vec(), 0.0, Some(1)))
                .collect();
        }
    }
    let mut groups = join(groups, threshold, wanted);
    if wanted.is_none() {
        groups = absorb(groups);
    }
    for group in &mut groups {
        group.members.sort_unstable();
    }
    groups.sort_by_key(|group| group.members.first().copied());
    let mut voices = vec![0; vectors.len()];
    for (voice, group) in groups.iter().enumerate() {
        for member in &group.members {
            voices[*member] = voice;
        }
    }
    voices
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vectors(count: usize, voices: usize) -> Vec<Vec<f32>> {
        let mut state = 9_u32;
        let mut noise = || {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            (state >> 16) as f32 / 65_536.0 - 0.5
        };
        let raw = |place: usize| -> Vec<f32> {
            (0..32)
                .map(|at| f32::from(u8::from(at == place % voices)) + 0.25 * noise())
                .collect()
        };
        (0..count)
            .map(raw)
            .filter_map(|vector| unit(&vector))
            .collect()
    }

    #[test]
    fn voices_are_told_apart() {
        for count in [1, 2, 12, 300, 2_500] {
            let found = cluster(&vectors(count, 4), 0.5, None);
            let expected: Vec<usize> = (0..count).map(|place| place % 4).collect();
            assert_eq!(found, expected, "{count}");
        }
        assert!(cluster(&[], 0.5, None).is_empty());
    }

    #[test]
    fn a_cough_is_not_one_more_person() {
        let mut all = vectors(40, 2);
        let cough: Vec<f32> = (0..32).map(|at| f32::from(u8::from(at == 9))).collect();
        all.insert(20, cough.clone());
        assert_eq!(cluster(&all, 0.5, None).iter().max(), Some(&1));
        all.extend([cough.clone(), cough]);
        assert_eq!(cluster(&all, 0.5, None).iter().max(), Some(&2));
    }

    #[test]
    fn a_known_number_of_voices_is_kept() {
        let found = cluster(&vectors(40, 4), 0.99, Some(4));
        assert_eq!(found.iter().max(), Some(&3));
        assert_eq!(cluster(&vectors(40, 4), 0.0, Some(1)), [0; 40]);
    }
}
