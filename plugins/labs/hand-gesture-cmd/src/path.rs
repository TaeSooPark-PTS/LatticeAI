use crate::{hands, Hand, Picture};

/// A movement crosses at least this share of the picture.
const FAR: f32 = 0.3;
/// Sideways drift of a movement, as a share of its length.
const DRIFT: f32 = 0.5;
/// How much of the way a hand took must lead towards its end.
const STRAIGHT: f32 = 0.85;
/// A still hand stays within this share of the picture.
const STILL: f32 = 0.05;
/// Between two pictures a hand moves at most this far.
const LEAP: f32 = 0.45;
const FEWEST: usize = 4;

/// What an open hand did, seen from the person and not from the camera.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Movement {
    Left,
    Right,
    Up,
    Down,
    /// The open hand stood still.
    Hold,
}

fn between(one: &Hand, other: &Hand) -> f32 {
    (one.x - other.x).hypot(one.y - other.y)
}

/// The same hand from picture to picture. It starts at the first open hand, because a face is
/// skin too but has no fingers.
fn follow(seen: &[Vec<Hand>]) -> Vec<Option<Hand>> {
    let open = |hands: &[Hand]| hands.iter().copied().find(Hand::is_open);
    let mut last: Option<Hand> = None;
    seen.iter()
        .map(|hands| {
            let next = match last {
                None => open(hands),
                Some(last) => hands
                    .iter()
                    .copied()
                    .filter(|hand| {
                        between(hand, &last) <= LEAP
                            && (0.6..=1.6).contains(&(hand.palm / last.palm))
                    })
                    .min_by(|one, other| {
                        let cost = |hand: &Hand| {
                            between(hand, &last) + if hand.is_open() { 0.0 } else { LEAP }
                        };
                        cost(one).total_cmp(&cost(other))
                    }),
            };
            if next.is_some() {
                last = next;
            }
            next
        })
        .collect()
}

/// The movement of an open hand in pictures that follow each other, if there is a clear one.
pub fn movement(pictures: &[Picture]) -> Option<Movement> {
    let seen: Vec<Vec<Hand>> = pictures.iter().map(hands).collect();
    let track = follow(&seen);
    let hand: Vec<Hand> = track.iter().flatten().copied().collect();
    let open = hand.iter().filter(|hand| hand.is_open()).count();
    if hand.len() < FEWEST || open * 3 < hand.len() * 2 {
        return None;
    }
    let (first, last) = (hand.first()?, hand.last()?);
    let (dx, dy) = (last.x - first.x, last.y - first.y);
    let walked: f32 = hand.windows(2).map(|two| between(&two[0], &two[1])).sum();
    let farthest = hand
        .iter()
        .map(|one| between(one, first))
        .fold(0.0, f32::max);
    if farthest <= STILL {
        return (hand.len() == pictures.len()).then_some(Movement::Hold);
    }
    let (along, across) = if dx.abs() > dy.abs() {
        (dx, dy)
    } else {
        (dy, dx)
    };
    if along.abs() < FAR || across.abs() > DRIFT * along.abs() || dx.hypot(dy) < STRAIGHT * walked {
        return None;
    }
    Some(match (dx.abs() > dy.abs(), along > 0.0) {
        (true, true) => Movement::Left,
        (true, false) => Movement::Right,
        (false, true) => Movement::Down,
        (false, false) => Movement::Up,
    })
}
