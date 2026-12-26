//! Edits with vector clocks, and how two histories of one document join.

use std::collections::BTreeMap;

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::seal::{open, seal, Envelope};
use crate::{hex_id, parse_id, Error, Id, Result};

/// One state of one document, with the edits of each device that it has seen.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Edit {
    pub document: Id,
    pub clock: BTreeMap<Id, u64>,
    /// When the document changed, as its own device wrote it.
    pub stamp: String,
    /// The content. Nothing at all means that the document was deleted.
    pub value: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Written {
    document: String,
    clock: BTreeMap<String, u64>,
    stamp: String,
    value: String,
}

impl Edit {
    /// Whether this edit has seen everything that `other` has.
    pub fn covers(&self, other: &Self) -> bool {
        other
            .clock
            .iter()
            .all(|(device, count)| self.clock.get(device) >= Some(count))
    }

    pub fn is_deletion(&self) -> bool {
        self.value.is_empty()
    }

    pub fn digest(&self) -> Id {
        digest(&self.value)
    }

    pub(crate) fn is_valid(&self) -> bool {
        !self.clock.is_empty() && self.clock.values().all(|count| *count > 0)
    }

    pub fn to_bytes(&self) -> Result<Vec<u8>> {
        let clock = self.clock.iter();
        serde_json::to_vec(&Written {
            document: hex_id(self.document),
            clock: clock.map(|(id, count)| (hex_id(*id), *count)).collect(),
            stamp: self.stamp.clone(),
            value: STANDARD.encode(&self.value),
        })
        .map_err(|_| Error::Invalid)
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let written: Written = serde_json::from_slice(bytes).map_err(|_| Error::Invalid)?;
        let clock = written
            .clock
            .iter()
            .map(|(id, count)| Ok((parse_id(id)?, *count)))
            .collect::<Result<BTreeMap<_, _>>>()?;
        let edit = Self {
            document: parse_id(&written.document)?,
            clock,
            stamp: written.stamp,
            value: STANDARD.decode(written.value).map_err(|_| Error::Invalid)?,
        };
        if edit.is_valid() {
            Ok(edit)
        } else {
            Err(Error::Invalid)
        }
    }

    /// Seals the edit for the devices that share `workspace`.
    pub fn encrypt(&self, workspace: Id, key: &Id) -> Result<Envelope> {
        seal(key, &workspace, &self.to_bytes()?)
    }

    pub fn decrypt(workspace: Id, key: &Id, envelope: &Envelope) -> Result<Self> {
        Self::from_bytes(&open(key, &workspace, envelope)?)
    }
}

pub fn digest(value: &[u8]) -> Id {
    Sha256::digest(value).into()
}

/// Joins `edit` into the newest known states of its document. Tells whether anything changed.
///
/// The states end up the same whatever the order in which edits arrive. More than one state means
/// that devices changed the document without knowing of each other, and none of them is lost.
/// Devices that made the same change are not in conflict: their states become one.
pub fn join(heads: &mut Vec<Edit>, mut edit: Edit) -> bool {
    if heads
        .iter()
        .any(|head| head.covers(&edit) && !edit.covers(head))
    {
        return false;
    }
    let before = heads.clone();
    heads.retain(|head| {
        let same = head.value == edit.value;
        if same {
            for (device, count) in &head.clock {
                let own = edit.clock.entry(*device).or_insert(*count);
                *own = (*own).max(*count);
            }
            if head.stamp > edit.stamp {
                edit.stamp.clone_from(&head.stamp);
            }
        }
        !same
    });
    heads.retain(|head| !edit.covers(head) || head.covers(&edit));
    heads.push(edit);
    heads.sort_by(|a, b| {
        a.clock
            .cmp(&b.clock)
            .then_with(|| a.value.cmp(&b.value))
            .then_with(|| a.stamp.cmp(&b.stamp))
    });
    *heads != before
}

/// The state that every device shows while a conflict is open.
///
/// A change wins over a deletion, then the later one wins.
pub fn shown(heads: &[Edit]) -> Option<&Edit> {
    heads
        .iter()
        .max_by_key(|head| (!head.is_deletion(), &head.stamp, &head.value))
}

/// The next edit of `device`, made while it saw `base` out of `heads`.
///
/// Heads that were not seen stay as they are, so an edit never settles a conflict by accident.
pub fn next(
    heads: &[Edit],
    base: &[&Edit],
    device: Id,
    document: Id,
    stamp: String,
    value: Vec<u8>,
) -> Edit {
    let mut clock: BTreeMap<Id, u64> = BTreeMap::new();
    for (id, count) in base.iter().flat_map(|edit| &edit.clock) {
        let own = clock.entry(*id).or_insert(*count);
        *own = (*own).max(*count);
    }
    let highest = heads.iter().filter_map(|head| head.clock.get(&device));
    clock.insert(device, highest.max().copied().unwrap_or(0) + 1);
    Edit {
        document,
        clock,
        stamp,
        value,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn edit(clock: &[(u8, u64)], value: &[u8]) -> Edit {
        Edit {
            document: [9; 32],
            clock: clock.iter().map(|(id, n)| ([*id; 32], *n)).collect(),
            stamp: format!("{:?}", clock.last()),
            value: value.to_vec(),
        }
    }

    #[test]
    fn concurrent_edits_stay_as_branches_in_every_order() {
        let edits = [
            edit(&[(1, 1)], b"one"),
            edit(&[(2, 1)], b"two"),
            edit(&[(1, 2)], b"three"),
        ];
        let mut expected: Option<Vec<Edit>> = None;
        for order in [
            [0, 1, 2],
            [0, 2, 1],
            [1, 0, 2],
            [1, 2, 0],
            [2, 0, 1],
            [2, 1, 0],
        ] {
            let mut heads = Vec::new();
            for index in order.into_iter().chain([0]) {
                join(&mut heads, edits[index].clone());
            }
            assert_eq!(heads.len(), 2);
            assert_eq!(&heads, expected.get_or_insert_with(|| heads.clone()));
        }
    }

    #[test]
    fn the_same_change_on_two_devices_is_no_conflict() {
        let mut heads = vec![edit(&[(1, 1)], b"same")];
        assert!(join(&mut heads, edit(&[(2, 1)], b"same")));
        assert_eq!(heads.len(), 1);
        assert_eq!(heads[0].clock.len(), 2);
        assert!(!join(&mut heads, edit(&[(1, 1)], b"same")));
    }

    #[test]
    fn a_local_edit_replaces_only_the_branch_it_was_made_on() {
        let mut heads = vec![edit(&[(1, 1)], b"mine"), edit(&[(2, 1)], b"theirs")];
        let on_mine = next(
            &heads,
            &[&heads[0]],
            [1; 32],
            [9; 32],
            "z".into(),
            b"more".to_vec(),
        );
        assert!(join(&mut heads, on_mine));
        assert_eq!(heads.len(), 2);
        assert!(heads.iter().any(|head| head.value == b"theirs"));
        let all: Vec<&Edit> = heads.iter().collect();
        let settled = next(&heads, &all, [2; 32], [9; 32], "z".into(), b"both".to_vec());
        assert!(join(&mut heads, settled));
        assert_eq!(heads.len(), 1);
    }

    #[test]
    fn a_change_is_shown_before_a_deletion_and_a_later_one_before_an_earlier_one() {
        let mut early = edit(&[(1, 1)], b"early");
        early.stamp = "2026-01-01".into();
        let mut late = edit(&[(2, 1)], b"late");
        late.stamp = "2026-01-02".into();
        let mut gone = edit(&[(3, 1)], b"");
        gone.stamp = "2026-01-03".into();
        let heads = [gone, early, late.clone()];
        assert_eq!(shown(&heads), Some(&late));
        assert_eq!(shown(&[]), None);
    }

    #[test]
    fn an_edit_without_a_clock_or_with_a_zero_is_refused() {
        for clock in [&[][..], &[(1, 0)][..]] {
            let bytes = edit(clock, b"x").to_bytes().unwrap();
            assert_eq!(Edit::from_bytes(&bytes), Err(Error::Invalid));
        }
        let good = edit(&[(1, 1)], b"x");
        let sealed = good.encrypt([1; 32], &[2; 32]).unwrap();
        assert_eq!(Edit::decrypt([1; 32], &[2; 32], &sealed), Ok(good));
        assert!(Edit::decrypt([3; 32], &[2; 32], &sealed).is_err());
    }

    /// Three devices edit, exchange in any order, lose exchanges and end up equal.
    #[test]
    fn devices_converge_whatever_the_order() {
        let mut state = 0x9e37_79b9_7f4a_7c15_u64;
        let mut roll = |limit: usize| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            usize::try_from(state % limit as u64).unwrap()
        };
        for _ in 0..300 {
            let mut devices: [Vec<Edit>; 3] = Default::default();
            for step in 0..12 {
                let at = roll(3);
                if roll(2) == 0 {
                    let heads = devices[at].clone();
                    let base: Vec<&Edit> = shown(&heads).into_iter().collect();
                    let value = vec![u8::try_from(roll(3)).unwrap(); roll(2)];
                    let id = [u8::try_from(at).unwrap(); 32];
                    let made = next(&heads, &base, id, [9; 32], format!("{step:02}"), value);
                    join(&mut devices[at], made);
                } else {
                    let from = devices[roll(3)].clone();
                    for edit in from {
                        join(&mut devices[at], edit);
                    }
                }
            }
            for _ in 0..3 {
                for at in 0..3 {
                    for other in 0..3 {
                        for edit in devices[other].clone() {
                            join(&mut devices[at], edit);
                        }
                    }
                }
            }
            assert_eq!(devices[0], devices[1]);
            assert_eq!(devices[1], devices[2]);
        }
    }
}
