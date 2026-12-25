//! Works out the height of every contour from a few labels.
//!
//! Contours split the map into areas that lie inside each other like boxes. Two areas on both sides
//! of a contour differ by exactly one step, so a label limits the heights of all others. A height
//! counts as certain only when no other one agrees with all labels.

use crate::tidy::{Line, Place, PARTS};

/// How a height was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Basis {
    /// Written on the contour.
    Label,
    /// The only height that agrees with the labels.
    Certain,
    /// The usual shape of land: rings rise towards their middle and slopes go on.
    Assumed,
    /// The line has an end inside the map, or no label is known.
    Undecided,
}

/// A height in steps above the lowest label, and how it was found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Height {
    pub step: i64,
    pub basis: Basis,
}

/// The height of a line, in steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Known {
    pub line: usize,
    pub step: i64,
    /// Whether a person gave it. Such a height wins over one that was read.
    pub given: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Steps(Vec<u64>);

impl Steps {
    fn all(count: usize) -> Self {
        let mut words = vec![u64::MAX; count.div_ceil(64)];
        if let (Some(last), true) = (words.last_mut(), !count.is_multiple_of(64)) {
            *last = (1 << (count % 64)) - 1;
        }
        Self(words)
    }

    fn none(count: usize) -> Self {
        Self(vec![0; count.div_ceil(64)])
    }

    fn has(&self, index: usize) -> bool {
        self.0
            .get(index / 64)
            .is_some_and(|word| word >> (index % 64) & 1 == 1)
    }

    fn set(&mut self, index: usize) {
        if let Some(word) = self.0.get_mut(index / 64) {
            *word |= 1 << (index % 64);
        }
    }

    fn up(&self) -> Self {
        let mut carry = 0;
        Self(
            self.0
                .iter()
                .map(|word| {
                    let moved = word << 1 | carry;
                    carry = word >> 63;
                    moved
                })
                .collect(),
        )
    }

    fn down(&self) -> Self {
        let count = self.0.len();
        Self(
            (0..count)
                .map(|k| self.0[k] >> 1 | self.0.get(k + 1).map_or(0, |next| next << 63))
                .collect(),
        )
    }

    fn and(&mut self, other: &Self) {
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word &= other;
        }
    }

    fn or(mut self, other: &Self) -> Self {
        for (word, other) in self.0.iter_mut().zip(&other.0) {
            *word |= other;
        }
        self
    }

    fn is_empty(&self) -> bool {
        self.0.iter().all(|word| *word == 0)
    }

    fn count(&self) -> u32 {
        self.0.iter().map(|word| word.count_ones()).sum()
    }

    /// The levels next to these ones, across a contour with this height.
    fn across(&self, label: Option<usize>) -> Self {
        let Some(label) = label else {
            return self.up().or(&self.down());
        };
        let mut found = Self::none(self.0.len() * 64);
        if label > 0 && self.has(label - 1) {
            found.set(label);
        }
        if label > 0 && self.has(label) {
            found.set(label - 1);
        }
        found
    }
}

/// How the areas of a map lie inside each other.
#[derive(Debug)]
pub struct Nest {
    /// Lines from the largest area to the smallest one.
    order: Vec<usize>,
    parent: Vec<Option<usize>>,
    children: Vec<Vec<usize>>,
    roots: Vec<usize>,
    member: Vec<bool>,
    closed: Vec<bool>,
}

fn area(places: &[Place]) -> f64 {
    (0..places.len())
        .map(|k| {
            let (a, b) = (places[k], places[(k + 1) % places.len()]);
            a.0 as f64 * b.1 as f64 - b.0 as f64 * a.1 as f64
        })
        .sum::<f64>()
        / 2.0
}

fn contains(places: &[Place], (x, y): (f64, f64)) -> bool {
    let mut inside = false;
    for k in 0..places.len() {
        let (a, b) = (places[k], places[(k + 1) % places.len()]);
        let (ax, ay, bx, by) = (a.0 as f64, a.1 as f64, b.0 as f64, b.1 as f64);
        if (ay > y) != (by > y) && x < (bx - ax) * (y - ay) / (by - ay) + ax {
            inside = !inside;
        }
    }
    inside
}

/// Distance along the edge of the map, or nothing for a place inside it.
fn along((x, y): Place, (wide, high): Place) -> Option<i64> {
    let near = PARTS / 2;
    if y <= near {
        Some(x)
    } else if x >= wide - near {
        Some(wide + y)
    } else if y >= high - near {
        Some(wide + high + wide - x)
    } else if x <= near {
        Some(2 * wide + high + high - y)
    } else {
        None
    }
}

/// The smaller of the two areas that an open line cuts off.
fn cut_off(line: &Line, size: Place) -> Option<Vec<Place>> {
    let from = along(*line.places.last()?, size)?;
    let to = along(*line.places.first()?, size)?;
    let (wide, high) = size;
    let whole = 2 * (wide + high);
    let corners = [
        (0, (0, 0)),
        (wide, (wide, 0)),
        (wide + high, (wide, high)),
        (2 * wide + high, (0, high)),
    ];
    let round = |clockwise: bool| {
        let way = |at: i64| {
            if clockwise {
                (at - from).rem_euclid(whole)
            } else {
                (from - at).rem_euclid(whole)
            }
        };
        let end = way(to);
        let mut met: Vec<(i64, Place)> = corners
            .iter()
            .map(|(at, place)| (way(*at), *place))
            .filter(|(at, _)| *at > 0 && *at < end)
            .collect();
        met.sort_unstable();
        let mut places = line.places.clone();
        places.extend(met.into_iter().map(|(_, place)| place));
        places
    };
    let (one, two) = (round(true), round(false));
    if area(&one).abs() <= area(&two).abs() {
        Some(one)
    } else {
        Some(two)
    }
}

/// Labels that do not contradict each other.
struct Agreed {
    labels: Vec<Option<usize>>,
    seen: Vec<Steps>,
    refused: Vec<usize>,
}

impl Nest {
    /// Finds which area lies in which. `size` is the largest place of the map.
    pub fn of(lines: &[Line], size: Place) -> Self {
        let areas: Vec<Option<Vec<Place>>> = lines
            .iter()
            .map(|line| {
                if line.closed {
                    Some(line.places.clone())
                } else {
                    cut_off(line, size)
                }
            })
            .collect();
        let sizes: Vec<f64> = areas
            .iter()
            .map(|places| places.as_ref().map_or(0.0, |places| area(places).abs()))
            .collect();
        let boxes: Vec<[i64; 4]> = areas
            .iter()
            .map(|places| {
                let mut found = [i64::MAX, i64::MAX, i64::MIN, i64::MIN];
                for (x, y) in places.iter().flatten() {
                    found = [
                        found[0].min(*x),
                        found[1].min(*y),
                        found[2].max(*x),
                        found[3].max(*y),
                    ];
                }
                found
            })
            .collect();
        let mut order: Vec<usize> = (0..lines.len()).filter(|k| areas[*k].is_some()).collect();
        order.sort_by(|a, b| sizes[*b].total_cmp(&sizes[*a]));
        let mut parent = vec![None; lines.len()];
        let mut children = vec![Vec::new(); lines.len()];
        let mut roots = Vec::new();
        for (rank, index) in order.iter().enumerate() {
            let line = &lines[*index];
            let (a, b) = line.segment(line.segments() / 2);
            let probe = ((a.0 + b.0) as f64 / 2.0, (a.1 + b.1) as f64 / 2.0);
            let around = order[..rank].iter().rev().find(|other| {
                let [left, top, right, bottom] = boxes[**other];
                probe.0 >= left as f64
                    && probe.0 <= right as f64
                    && probe.1 >= top as f64
                    && probe.1 <= bottom as f64
                    && areas[**other]
                        .as_ref()
                        .is_some_and(|places| contains(places, probe))
            });
            parent[*index] = around.copied();
            match around {
                Some(other) => children[*other].push(*index),
                None => roots.push(*index),
            }
        }
        Self {
            order,
            parent,
            children,
            roots,
            member: areas.iter().map(Option::is_some).collect(),
            closed: lines.iter().map(|line| line.closed).collect(),
        }
    }

    fn depth(&self) -> usize {
        let mut depth = vec![0; self.parent.len()];
        let mut most = 0;
        for index in &self.order {
            depth[*index] = self.parent[*index].map_or(0, |parent| depth[parent]) + 1;
            most = most.max(depth[*index]);
        }
        most
    }

    /// Levels that every area may have, seen from the areas inside it. The last one is the whole map.
    fn upward(&self, labels: &[Option<usize>], count: usize) -> Vec<Steps> {
        let mut seen = vec![Steps::all(count); self.parent.len() + 1];
        let all = self.parent.len();
        for index in self.order.iter().rev() {
            let message = seen[*index].across(labels[*index]);
            seen[self.parent[*index].unwrap_or(all)].and(&message);
        }
        seen
    }

    /// Takes the labels one by one and refuses those that contradict the ones before.
    fn agree(
        &self,
        known: &[(usize, Known)],
        count: usize,
        level: impl Fn(i64) -> Option<usize>,
    ) -> Agreed {
        let mut labels = vec![None; self.parent.len()];
        let mut seen = self.upward(&labels, count);
        let mut refused = Vec::new();
        for (index, label) in known {
            let Some(step) = level(label.step) else {
                refused.push(*index);
                continue;
            };
            if let Some(there) = labels[label.line] {
                if there != step {
                    refused.push(*index);
                }
                continue;
            }
            labels[label.line] = Some(step);
            let tried = self.upward(&labels, count);
            if tried.iter().any(Steps::is_empty) {
                labels[label.line] = None;
                refused.push(*index);
            } else {
                seen = tried;
            }
        }
        Agreed {
            labels,
            seen,
            refused,
        }
    }

    /// Gives every line its height. Returns also the labels that contradict surer ones.
    pub fn heights(&self, known: &[Known]) -> (Vec<Height>, Vec<usize>) {
        const MOST: usize = 4_096;
        let undecided = Height {
            step: 0,
            basis: Basis::Undecided,
        };
        let mut heights = vec![undecided; self.parent.len()];
        let usable: Vec<(usize, Known)> = known
            .iter()
            .copied()
            .enumerate()
            .filter(|(_, label)| self.member[label.line])
            .collect();
        let refused = Vec::new();
        let mut steps: Vec<i64> = usable.iter().map(|(_, label)| label.step).collect();
        steps.sort_unstable();
        let given_first = usable.iter().find(|(_, label)| label.given);
        let Some(first) = given_first
            .map(|(_, label)| label.step)
            .or(steps.get(steps.len() / 2).copied())
        else {
            return (heights, refused);
        };
        let reach = (self.depth() * 2 + 2).min(MOST / 4);
        let near = |step: i64| step.abs_diff(first) as usize <= MOST / 4;
        let least = usable
            .iter()
            .map(|(_, label)| label.step)
            .filter(|step| near(*step))
            .min()
            .unwrap_or(first)
            - reach as i64;
        let most = usable
            .iter()
            .map(|(_, label)| label.step)
            .filter(|step| near(*step))
            .max()
            .unwrap_or(first)
            + reach as i64;
        let count = (most - least + 1) as usize;
        let given = usable.iter().filter(|(_, label)| label.given).count();
        let seeds = if given > 0 {
            1
        } else {
            usable.len().clamp(1, 24)
        };
        let mut best: Option<Agreed> = None;
        for seed in 0..seeds {
            let mut order = usable.clone();
            if given == 0 {
                order[..=seed].rotate_right(1);
            }
            let agreed = self.agree(&order, count, |step| {
                near(step).then(|| (step - least) as usize)
            });
            if best
                .as_ref()
                .is_none_or(|best| agreed.refused.len() < best.refused.len())
            {
                let whole = agreed.refused.is_empty();
                best = Some(agreed);
                if whole {
                    break;
                }
            }
        }
        let Some(Agreed {
            labels,
            seen,
            refused,
        }) = best
        else {
            return (heights, refused);
        };
        if given == 0 && refused.len() * 2 >= usable.len() {
            return (heights, usable.iter().map(|(index, _)| *index).collect());
        }
        let certain = self.certain(&labels, &seen, count);
        let chosen = self.likely(&labels, &seen, count);
        for index in &self.order {
            heights[*index] = Height {
                step: chosen[*index] as i64 + least,
                basis: if labels[*index].is_some() {
                    Basis::Label
                } else if certain[*index] {
                    Basis::Certain
                } else {
                    Basis::Assumed
                },
            };
        }
        (heights, refused)
    }

    fn inside(&self, index: Option<usize>) -> &[usize] {
        index.map_or(&self.roots, |index| &self.children[index])
    }

    /// Whether only one height is possible for each line.
    fn certain(&self, labels: &[Option<usize>], seen: &[Steps], count: usize) -> Vec<bool> {
        let all = self.parent.len();
        let mut found = vec![false; all];
        let mut above = vec![Steps::all(count); all + 1];
        for parent in std::iter::once(None).chain(self.order.iter().copied().map(Some)) {
            let inside = self.inside(parent);
            let messages: Vec<Steps> = inside
                .iter()
                .map(|child| seen[*child].across(labels[*child]))
                .collect();
            let mut after = vec![Steps::all(count); inside.len() + 1];
            for k in (0..inside.len()).rev() {
                after[k] = after[k + 1].clone();
                after[k].and(&messages[k]);
            }
            let mut before = above[parent.unwrap_or(all)].clone();
            for (k, child) in inside.iter().enumerate() {
                let mut others = before.clone();
                others.and(&after[k + 1]);
                let own = &seen[*child];
                let mut low = others.up();
                low.and(own);
                let mut high = own.up();
                high.and(&others);
                found[*child] = labels[*child].is_some() || low.or(&high).count() == 1;
                above[*child] = others.across(labels[*child]);
                before.and(&messages[k]);
            }
        }
        found
    }

    /// The most usual heights among the possible ones.
    fn likely(&self, labels: &[Option<usize>], seen: &[Steps], count: usize) -> Vec<usize> {
        const NEVER: u32 = u32::MAX / 4;
        let all = self.parent.len();
        let price = |rises: bool, from: Option<bool>, closed: bool| {
            u32::from(closed && !rises) * 2 + u32::from(from.is_some_and(|from| from != rises))
        };
        let fits = |line: usize, outer: usize, inner: usize| {
            labels[line].is_none_or(|label| outer.max(inner) == label)
        };
        let mut cost = vec![vec![[0_u32; 2]; count]; all + 1];
        let best = |cost: &[Vec<[u32; 2]>], child: usize, level: usize, from: Option<bool>| {
            [(level + 1, true), (level.wrapping_sub(1), false)]
                .into_iter()
                .filter(|(next, _)| *next < count && fits(child, level, *next))
                .map(|(next, rises)| {
                    let sum = cost[child][next][usize::from(rises)].saturating_add(price(
                        rises,
                        from,
                        self.closed[child],
                    ));
                    (sum, next, rises)
                })
                .min_by_key(|option| option.0)
                .unwrap_or((NEVER, level, true))
        };
        for area in self
            .order
            .iter()
            .rev()
            .copied()
            .map(Some)
            .chain(std::iter::once(None))
        {
            let at = area.unwrap_or(all);
            let mut own = vec![[0_u32; 2]; count];
            for (level, own) in own.iter_mut().enumerate() {
                for (rises, own) in own.iter_mut().enumerate() {
                    let from = area.map(|_| rises == 1);
                    *own = if seen[at].has(level) {
                        self.inside(area)
                            .iter()
                            .map(|child| best(&cost, *child, level, from).0)
                            .fold(0, |sum: u32, one| sum.saturating_add(one).min(NEVER))
                    } else {
                        NEVER
                    };
                }
            }
            cost[at] = own;
        }
        let middle = labels.iter().flatten().copied().min().unwrap_or(count / 2);
        let start = (0..count)
            .min_by_key(|level| (cost[all][*level][0], level.abs_diff(middle)))
            .unwrap_or(0);
        let mut levels = vec![(start, None); all + 1];
        let mut heights = vec![0; all];
        for area in std::iter::once(None).chain(self.order.iter().copied().map(Some)) {
            let (level, from) = levels[area.unwrap_or(all)];
            for child in self.inside(area) {
                let (_, next, rises) = best(&cost, *child, level, from);
                levels[*child] = (next, Some(rises));
                heights[*child] = level.max(next);
            }
        }
        heights
    }
}
