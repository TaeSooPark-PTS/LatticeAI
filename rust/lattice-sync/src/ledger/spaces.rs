use rusqlite::{params, OptionalExtension, Transaction};
use serde_json::Value;
use sha2::{Digest, Sha256};

use super::{as_id, broken, count, number, Ledger};
use crate::seal::{open, seal, Envelope};
use crate::{random, Error, Id, Result};

/// A workspace that this device shares with others.
#[derive(Debug, Clone, PartialEq)]
pub struct Space {
    pub id: Id,
    /// The workspace on this device. Another device may give it another name.
    pub workspace: String,
    /// Who on this device owns what arrives.
    pub owner: String,
    pub name: String,
    /// What the owner chose to share. The caller gives it a meaning.
    pub policy: Value,
    pub members: Vec<Id>,
}

/// A workspace that another device wants to share and nobody here accepted yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Offer {
    pub space: Id,
    pub device: Id,
    pub name: String,
}

/// Which key of a workspace a device has. The higher one is in use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct KeyState {
    pub epoch: u64,
    /// Tells two keys of one epoch apart without giving either away.
    pub tag: [u8; 8],
}

pub(super) struct SpaceKey {
    pub(super) key: Id,
    epoch: u64,
}

impl SpaceKey {
    fn state(&self) -> KeyState {
        let digest = Sha256::new()
            .chain_update(b"lattice.space.tag.v1")
            .chain_update(self.key)
            .finalize();
        let mut tag = [0; 8];
        tag.copy_from_slice(&digest[..8]);
        KeyState {
            epoch: self.epoch,
            tag,
        }
    }
}

impl Ledger {
    /// Starts to share a workspace of this device. Nobody has it until [`Ledger::share`].
    pub fn create_space(&self, workspace: &str, owner: &str, name: &str) -> Result<Space> {
        let (id, key) = (random()?, random()?);
        self.insert_space(id, &key, 1, workspace, owner, name)?;
        self.space(id)
    }

    fn insert_space(
        &self,
        id: Id,
        key: &Id,
        epoch: u64,
        workspace: &str,
        owner: &str,
        name: &str,
    ) -> Result<()> {
        let wrapped = self.wrap(&id, key)?;
        self.change(|txn| {
            let used: bool = txn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM spaces WHERE id = ?1 OR workspace = ?2)",
                    params![id.as_slice(), workspace],
                    |row| row.get(0),
                )
                .map_err(broken)?;
            if used {
                return Err(Error::Conflict);
            }
            txn.execute(
                "INSERT INTO spaces (id, workspace, owner, name, key, epoch) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    id.as_slice(),
                    workspace,
                    owner,
                    name,
                    wrapped,
                    number(epoch)
                ],
            )
            .map(|_| ())
            .map_err(broken)
        })
    }

    pub fn spaces(&self) -> Result<Vec<Space>> {
        self.read(|conn| {
            let mut members = conn
                .prepare("SELECT device FROM members WHERE space = ?1 ORDER BY device")
                .map_err(broken)?;
            let mut statement = conn
                .prepare("SELECT id, workspace, owner, name, policy FROM spaces ORDER BY rowid")
                .map_err(broken)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                        row.get::<_, String>(4)?,
                    ))
                })
                .map_err(broken)?;
            let mut spaces = Vec::new();
            for row in rows {
                let (id, workspace, owner, name, policy) = row.map_err(broken)?;
                let devices = members
                    .query_map([&id], |row| row.get::<_, Vec<u8>>(0))
                    .map_err(broken)?;
                spaces.push(Space {
                    members: devices
                        .map(|device| as_id(device.map_err(broken)?))
                        .collect::<Result<_>>()?,
                    id: as_id(id)?,
                    workspace,
                    owner,
                    name,
                    policy: serde_json::from_str(&policy).map_err(|_| Error::Storage)?,
                });
            }
            Ok(spaces)
        })
    }

    pub fn space(&self, id: Id) -> Result<Space> {
        let mut spaces = self.spaces()?.into_iter();
        spaces.find(|space| space.id == id).ok_or(Error::Denied)
    }

    /// The space, when `device` is trusted and shares it.
    pub fn space_for(&self, id: Id, device: Id) -> Result<Space> {
        self.peers()?.authorize(device)?;
        let space = self.space(id)?;
        if space.members.contains(&device) {
            Ok(space)
        } else {
            Err(Error::Denied)
        }
    }

    /// Lets a trusted device have the workspace.
    pub fn share(&self, space: Id, device: Id) -> Result<()> {
        self.peers()?.authorize(device)?;
        self.space(space)?;
        self.change(|txn| join_space(txn, space, device))
    }

    /// Stops sharing with one device, and changes the key so that it reads nothing new.
    pub fn unshare(&self, space: Id, device: Id) -> Result<()> {
        self.change(|txn| {
            for table in ["members", "cursors"] {
                txn.execute(
                    &format!("DELETE FROM {table} WHERE space = ?1 AND device = ?2"),
                    params![space.as_slice(), device.as_slice()],
                )
                .map_err(broken)?;
            }
            self.rotate(txn, space)
        })
    }

    /// Forgets a shared workspace. What is in the graph stays.
    pub fn leave(&self, space: Id) -> Result<()> {
        self.change(|txn| {
            txn.execute("DELETE FROM spaces WHERE id = ?1", [space.as_slice()])
                .map(|_| ())
                .map_err(broken)
        })
    }

    pub fn set_policy(&self, space: Id, policy: &Value) -> Result<()> {
        self.change(|txn| {
            let changed = txn
                .execute(
                    "UPDATE spaces SET policy = ?2 WHERE id = ?1",
                    params![space.as_slice(), policy.to_string()],
                )
                .map_err(broken)?;
            (changed == 1).then_some(()).ok_or(Error::Denied)
        })
    }

    /// Keeps an offer until a person accepts or declines it.
    pub fn offer(&self, device: Id, space: Id, name: &str, epoch: u64, key: &Id) -> Result<()> {
        self.peers()?.authorize(device)?;
        let wrapped = self.wrap(&space, key)?;
        self.change(|txn| {
            txn.execute(
                "INSERT INTO offers (space, device, name, key, epoch) VALUES (?1, ?2, ?3, ?4, ?5) \
                 ON CONFLICT (space) DO UPDATE SET device = excluded.device, \
                 name = excluded.name, key = excluded.key, epoch = excluded.epoch",
                params![
                    space.as_slice(),
                    device.as_slice(),
                    name,
                    wrapped,
                    number(epoch)
                ],
            )
            .map(|_| ())
            .map_err(broken)
        })
    }

    pub fn offers(&self) -> Result<Vec<Offer>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare("SELECT space, device, name FROM offers ORDER BY rowid")
                .map_err(broken)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get(2)?,
                    ))
                })
                .map_err(broken)?;
            rows.map(|row| {
                let (space, device, name) = row.map_err(broken)?;
                Ok(Offer {
                    space: as_id(space)?,
                    device: as_id(device)?,
                    name,
                })
            })
            .collect()
        })
    }

    /// Joins an offered workspace to one of this device.
    pub fn accept(&self, space: Id, workspace: &str, owner: &str) -> Result<Space> {
        let (device, name, wrapped, epoch) = self.read(|conn| {
            conn.query_row(
                "SELECT device, name, key, epoch FROM offers WHERE space = ?1",
                [space.as_slice()],
                |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Vec<u8>>(2)?,
                        row.get::<_, i64>(3)?,
                    ))
                },
            )
            .optional()
            .map_err(broken)?
            .ok_or(Error::Denied)
        })?;
        let device = as_id(device)?;
        self.peers()?.authorize(device)?;
        let key = self.unwrap_key(&space, &wrapped)?;
        if self.space(space).is_ok() {
            self.adopt_key(space, count(epoch), &key)?;
        } else {
            self.insert_space(space, &key, count(epoch), workspace, owner, &name)?;
        }
        self.change(|txn| {
            join_space(txn, space, device)?;
            drop_offer(txn, space)
        })?;
        self.space(space)
    }

    pub fn decline(&self, space: Id) -> Result<()> {
        self.change(|txn| drop_offer(txn, space))
    }

    pub fn space_key(&self, space: Id) -> Result<Id> {
        self.read(|conn| self.key_of(conn, space))
            .map(|found| found.key)
    }

    pub fn key_state(&self, space: Id) -> Result<KeyState> {
        self.read(|conn| self.key_of(conn, space))
            .map(|found| found.state())
    }

    /// Takes a newer key from a member, after another device was shut out.
    pub fn adopt_key(&self, space: Id, epoch: u64, key: &Id) -> Result<()> {
        self.change(|txn| {
            let new = SpaceKey { key: *key, epoch };
            if new.state() > self.key_of(txn, space)?.state() {
                self.replace_key(txn, space, &new)
            } else {
                Ok(())
            }
        })
    }

    pub(super) fn key_of(&self, conn: &rusqlite::Connection, space: Id) -> Result<SpaceKey> {
        let (wrapped, epoch) = conn
            .query_row(
                "SELECT key, epoch FROM spaces WHERE id = ?1",
                [space.as_slice()],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?)),
            )
            .optional()
            .map_err(broken)?
            .ok_or(Error::Denied)?;
        Ok(SpaceKey {
            key: self.unwrap_key(&space, &wrapped)?,
            epoch: count(epoch),
        })
    }

    pub(super) fn rotate(&self, txn: &Transaction<'_>, space: Id) -> Result<()> {
        let epoch = self.key_of(txn, space)?.epoch + 1;
        let key = random()?;
        self.replace_key(txn, space, &SpaceKey { key, epoch })
    }

    fn replace_key(&self, txn: &Transaction<'_>, space: Id, new: &SpaceKey) -> Result<()> {
        let old = self.key_of(txn, space)?.key;
        let sealed: Vec<(i64, Vec<u8>)> = txn
            .prepare("SELECT seq, sealed FROM heads WHERE space = ?1")
            .and_then(|mut rows| {
                rows.query_map([space.as_slice()], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect()
            })
            .map_err(broken)?;
        for (seq, bytes) in sealed {
            let plain = open(&old, &space, &Envelope::from_bytes(&bytes)?)?;
            let again = seal(&new.key, &space, &plain)?.to_bytes();
            txn.prepare_cached("UPDATE heads SET sealed = ?2 WHERE seq = ?1")
                .and_then(|mut update| update.execute(params![seq, again]))
                .map_err(broken)?;
        }
        txn.execute(
            "UPDATE spaces SET key = ?2, epoch = ?3 WHERE id = ?1",
            params![
                space.as_slice(),
                self.wrap(&space, &new.key)?,
                number(new.epoch)
            ],
        )
        .map(|_| ())
        .map_err(broken)
    }
}

fn join_space(txn: &Transaction<'_>, space: Id, device: Id) -> Result<()> {
    txn.execute(
        "INSERT INTO members (space, device) VALUES (?1, ?2) ON CONFLICT DO NOTHING",
        params![space.as_slice(), device.as_slice()],
    )
    .map(|_| ())
    .map_err(broken)
}

fn drop_offer(txn: &Transaction<'_>, space: Id) -> Result<()> {
    txn.execute("DELETE FROM offers WHERE space = ?1", [space.as_slice()])
        .map(|_| ())
        .map_err(broken)
}
