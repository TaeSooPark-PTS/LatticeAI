use std::net::SocketAddr;

use rusqlite::params;

use super::{as_id, broken, count, number, Ledger};
use crate::pairing::Pairing;
use crate::{Error, Id, Peers, Result, Signature};

const KEPT_ADDRESSES: usize = 4;

/// Another device, as this one knows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub id: Id,
    pub name: String,
    /// Where it was seen, the latest first.
    pub addresses: Vec<SocketAddr>,
    pub revoked: bool,
    pub paired_at: u64,
    pub seen_at: Option<u64>,
}

impl Ledger {
    pub fn devices(&self) -> Result<Vec<Device>> {
        self.read(|conn| {
            let mut statement = conn
                .prepare(
                    "SELECT id, name, addresses, revoked, paired_at, seen_at FROM devices \
                     ORDER BY revoked, paired_at",
                )
                .map_err(broken)?;
            let rows = statement
                .query_map([], |row| {
                    Ok((
                        row.get::<_, Vec<u8>>(0)?,
                        row.get::<_, String>(2)?,
                        Device {
                            id: [0; 32],
                            name: row.get(1)?,
                            addresses: Vec::new(),
                            revoked: row.get(3)?,
                            paired_at: count(row.get(4)?),
                            seen_at: row.get::<_, Option<i64>>(5)?.map(count),
                        },
                    ))
                })
                .map_err(broken)?;
            rows.map(|row| {
                let (id, addresses, device) = row.map_err(broken)?;
                Ok(Device {
                    id: as_id(id)?,
                    addresses: serde_json::from_str(&addresses).map_err(|_| Error::Storage)?,
                    ..device
                })
            })
            .collect()
        })
    }

    pub fn known(&self, id: Id) -> Result<Device> {
        let mut devices = self.devices()?.into_iter();
        devices.find(|device| device.id == id).ok_or(Error::Denied)
    }

    pub fn peers(&self) -> Result<Peers> {
        let mut peers = Peers::default();
        for device in self.devices()? {
            if device.revoked {
                peers.revoked.insert(device.id);
            } else {
                peers.trusted.insert(device.id);
            }
        }
        Ok(peers)
    }

    /// Trusts the device of a pairing whose digits a person compared.
    pub fn trust(
        &self,
        pairing: &Pairing,
        proof: &Signature,
        observed: &str,
        name: &str,
        addresses: &[SocketAddr],
        now: u64,
    ) -> Result<()> {
        self.peers()?.pair(pairing, proof, observed)?;
        let kept = &addresses[..addresses.len().min(KEPT_ADDRESSES)];
        let addresses = serde_json::to_string(kept).map_err(|_| Error::Invalid)?;
        self.change(|txn| {
            // WHY: the condition closes the gap between the check above and this write.
            let added = txn
                .execute(
                    "INSERT INTO devices (id, name, addresses, paired_at) VALUES (?1, ?2, ?3, ?4) \
                     ON CONFLICT (id) DO UPDATE SET name = excluded.name, \
                     addresses = excluded.addresses, paired_at = excluded.paired_at \
                     WHERE revoked = 0",
                    params![pairing.peer().as_slice(), name, addresses, number(now)],
                )
                .map_err(broken)?;
            (added == 1).then_some(()).ok_or(Error::Denied)
        })
    }

    /// Never trusts a device again and changes the key of every workspace it could read.
    pub fn revoke(&self, id: Id) -> Result<()> {
        self.change(|txn| {
            let changed = txn
                .execute(
                    "UPDATE devices SET revoked = 1, addresses = '[]' WHERE id = ?1",
                    [id.as_slice()],
                )
                .map_err(broken)?;
            if changed != 1 {
                return Err(Error::Invalid);
            }
            let shared: Vec<Vec<u8>> = txn
                .prepare("SELECT space FROM members WHERE device = ?1")
                .and_then(|mut rows| rows.query_map([id.as_slice()], |row| row.get(0))?.collect())
                .map_err(broken)?;
            for table in ["members", "offers", "cursors"] {
                txn.execute(
                    &format!("DELETE FROM {table} WHERE device = ?1"),
                    [id.as_slice()],
                )
                .map_err(broken)?;
            }
            for space in shared {
                self.rotate(txn, as_id(space)?)?;
            }
            Ok(())
        })
    }

    /// Remembers where and when a trusted device was reached.
    pub fn seen(&self, id: Id, address: Option<SocketAddr>, now: u64) -> Result<()> {
        let mut device = self.known(id)?;
        if let Some(address) = address {
            device.addresses.retain(|known| *known != address);
            device.addresses.insert(0, address);
            device.addresses.truncate(KEPT_ADDRESSES);
        }
        let addresses = serde_json::to_string(&device.addresses).map_err(|_| Error::Invalid)?;
        self.change(|txn| {
            txn.execute(
                "UPDATE devices SET addresses = ?2, seen_at = ?3 WHERE id = ?1 AND revoked = 0",
                params![id.as_slice(), addresses, number(now)],
            )
            .map(|_| ())
            .map_err(broken)
        })
    }
}
