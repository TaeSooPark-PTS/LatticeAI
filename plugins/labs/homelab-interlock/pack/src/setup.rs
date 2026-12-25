//! What the owner describes once: the machine, its commands, and the relay of its emergency stop.

use std::collections::BTreeSet;

use hw_serial_pack::frame::from_hex;
use hw_serial_pack::port::{check_name, Settings};
use lattice_pack_sdk::{Bytes, ErrorCode, Host, PackError, PackResult, StoreOp};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::relay::Relay;

/// How long a test of the emergency stop counts.
pub const PROOF_MS: u64 = 12 * 60 * 60 * 1_000;
/// How long a prepared command waits for its confirmation.
pub const WAIT_MS: u64 = 120_000;
const SETUPS: &str = "setup/";
const PENDING: &str = "pending/";

/// Asks the machine whether it runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Status {
    pub hex: String,
    /// What the answer of a running machine starts with.
    pub running: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub name: String,
    pub hex: String,
    /// How long the emergency stop is watched after the command.
    #[serde(default = "usual_watch")]
    pub watch_seconds: u64,
}

fn usual_watch() -> u64 {
    10
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    pub name: String,
    /// The port of the machine.
    pub port: String,
    #[serde(default)]
    pub line: Settings,
    /// The port of the relay.
    pub device: String,
    #[serde(default)]
    pub relay_line: Settings,
    pub relay: Relay,
    pub status: Status,
    /// Stops the machine by command. It is sent when anything goes wrong.
    pub stop: String,
    pub commands: Vec<Command>,
}

fn same_place(one: &str, other: &str) -> bool {
    let real = |name: &str| std::fs::canonicalize(name).unwrap_or_else(|_| name.into());
    one == other || real(one) == real(other)
}

impl Setup {
    pub fn check(&self) -> PackResult<()> {
        check_name(&self.port)?;
        check_name(&self.device).map_err(|error| error.at("/device"))?;
        if same_place(&self.port, &self.device) {
            return Err(PackError::invalid(
                "the emergency stop needs a port of its own, apart from the machine",
            )
            .at("/device"));
        }
        let bytes = |text: &str, place: String| match from_hex(text) {
            Ok(bytes) if !bytes.is_empty() => Ok(()),
            Ok(_) => Err(PackError::invalid("is empty").at(place)),
            Err(error) => Err(error.at(place)),
        };
        bytes(&self.status.hex, "/status/hex".into())?;
        bytes(&self.status.running, "/status/running".into())?;
        bytes(&self.stop, "/stop".into())?;
        let mut names = BTreeSet::new();
        for (number, command) in self.commands.iter().enumerate() {
            bytes(&command.hex, format!("/commands/{number}/hex"))?;
            if !names.insert(&command.name) {
                return Err(PackError::invalid("this name is already taken")
                    .at(format!("/commands/{number}/name")));
            }
        }
        Ok(())
    }

    pub fn command(&self, name: &str) -> PackResult<&Command> {
        self.commands
            .iter()
            .find(|command| command.name == name)
            .ok_or_else(|| {
                PackError::new(ErrorCode::NotFound, "there is no such command").at("/command")
            })
    }
}

/// A setup and the last test of its emergency stop.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    pub setup: Setup,
    pub proven_at_ms: Option<u64>,
}

impl Kept {
    /// Until when commands are allowed. Without a test they never are.
    pub fn until_ms(&self, now_ms: u64) -> Option<u64> {
        self.proven_at_ms
            .filter(|at| *at <= now_ms)
            .map(|at| at + PROOF_MS)
            .filter(|until| *until > now_ms)
    }

    /// Refuses unless the emergency stop was tested lately. There is no way around it.
    pub fn check(&self, now_ms: u64) -> PackResult<()> {
        if self.until_ms(now_ms).is_some() {
            return Ok(());
        }
        Err(PackError::denied(
            "commands are off until a test shows that the emergency stop works by itself",
        ))
    }
}

/// A command that waits for its confirmation.
#[derive(Debug, Serialize, Deserialize)]
pub struct Pending {
    pub command: String,
    pub code: String,
    pub until_ms: u64,
}

fn encode<T: Serialize>(value: &T) -> PackResult<Bytes> {
    serde_json::to_vec(value)
        .map(Bytes)
        .map_err(|error| PackError::internal(error.to_string()))
}

fn decode<T: DeserializeOwned>(value: &Bytes) -> PackResult<T> {
    serde_json::from_slice(&value.0).map_err(|_| PackError::internal("a stored entry is damaged"))
}

fn put<T: Serialize>(key: String, value: &T) -> PackResult<StoreOp> {
    Ok(StoreOp::Put {
        key,
        value: encode(value)?,
        expected: None,
    })
}

/// Keeps a setup. A waiting command goes, since it was prepared for the setup before.
pub fn keep(host: &dyn Host, kept: &Kept) -> PackResult<()> {
    let name = &kept.setup.name;
    host.store_apply(&[
        put(format!("{SETUPS}{name}"), kept)?,
        StoreOp::Delete {
            key: format!("{PENDING}{name}"),
            expected: None,
        },
    ])
    .map(|_| ())
}

pub fn forget(host: &dyn Host, name: &str) -> PackResult<()> {
    let gone = |place: &str| StoreOp::Delete {
        key: format!("{place}{name}"),
        expected: None,
    };
    host.store_apply(&[gone(SETUPS), gone(PENDING)]).map(|_| ())
}

pub fn find(host: &dyn Host, name: &str) -> PackResult<Kept> {
    match host.store_get(&format!("{SETUPS}{name}"))? {
        Some(entry) => decode(&entry.value),
        None => Err(PackError::new(ErrorCode::NotFound, "there is no such machine").at("/name")),
    }
}

pub fn all(host: &dyn Host) -> PackResult<Vec<Kept>> {
    host.store_scan(SETUPS, None, 1_000)?
        .iter()
        .map(|entry| decode(&entry.value))
        .collect()
}

pub fn prepare(host: &dyn Host, name: &str, pending: &Pending) -> PackResult<()> {
    host.store_apply(&[put(format!("{PENDING}{name}"), pending)?])
        .map(|_| ())
}

/// Takes the waiting command away, whatever becomes of it: it can be tried only once.
pub fn take(host: &dyn Host, name: &str) -> PackResult<Option<Pending>> {
    let key = format!("{PENDING}{name}");
    let Some(entry) = host.store_get(&key)? else {
        return Ok(None);
    };
    host.store_apply(&[StoreOp::Delete {
        key,
        expected: Some(entry.version),
    }])?;
    decode(&entry.value).map(Some)
}
