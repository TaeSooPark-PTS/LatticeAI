//! Pages of packs for the owner's other devices on the same network.
//!
//! Nothing listens until an administrator switches one page on, and it switches itself off again.

mod boxes;
mod certificate;
pub mod routes;
mod site;

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use boxes::Boxes;
use certificate::Authority;
use lattice_base::resource::tasks;
use lattice_base::resource::WorkClass;
use lattice_packs::packs::Packs;
use lattice_plugin_api::types::{ErrorCode, PackError, PackResult};
use serde::Serialize;
use site::{Place, Site};
use tokio::sync::watch;

/// Ports it tries, apart from those of the application and of the screens.
pub const PORTS: std::ops::RangeInclusive<u16> = 4855..=4864;

const MOST_MINUTES: u64 = 120;

/// The computer as other devices find it.
#[derive(Debug, Clone)]
pub struct Own {
    pub name: String,
    pub address: Ipv4Addr,
}

struct On {
    pack: String,
    place: Place,
    until: Instant,
    end: watch::Sender<bool>,
}

/// The switch of the nearby pages.
pub struct Nearby {
    folder: PathBuf,
    boxes: Arc<Boxes>,
    own: fn() -> PackResult<Own>,
    on: Mutex<Option<On>>,
}

#[derive(Debug, Serialize)]
pub struct Shown {
    pub pack: String,
    pub origin: String,
    pub numeric: String,
    pub seconds: u64,
}

fn io(error: impl std::fmt::Display) -> PackError {
    PackError::new(ErrorCode::Unavailable, error.to_string())
}

#[cfg(unix)]
fn host_name() -> Option<String> {
    let mut text = [0_u8; 256];
    // SAFETY: the buffer is writable for its whole length, and the length given is one shorter.
    let answer = unsafe { libc::gethostname(text.as_mut_ptr().cast(), text.len() - 1) };
    let end = text.iter().position(|byte| *byte == 0)?;
    (answer == 0).then(|| String::from_utf8_lossy(&text[..end]).into_owned())
}

#[cfg(not(unix))]
fn host_name() -> Option<String> {
    std::env::var("COMPUTERNAME").ok()
}

/// The name that this computer answers to on its own network.
fn local_name(host: &str) -> Option<String> {
    let first = host.split('.').next()?.to_ascii_lowercase();
    let valid = !first.is_empty()
        && first.len() <= 63
        && !first.starts_with('-')
        && !first.ends_with('-')
        && first
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        && first != "localhost";
    valid.then(|| format!("{first}.local"))
}

/// What this computer is called and where it is.
pub fn own() -> PackResult<Own> {
    let address = crate::gateway::devices::network_address()
        .filter(|address| certificate::is_private(*address))
        .ok_or_else(|| {
            io("this computer is not on a private network, so no other device can come in")
        })?;
    let name = host_name()
        .and_then(|host| local_name(&host))
        .ok_or_else(|| io("this computer has no name that other devices can use"))?;
    Ok(Own { name, address })
}

fn now() -> Duration {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
}

impl Nearby {
    pub fn new(folder: &Path, own: fn() -> PackResult<Own>) -> Self {
        Self {
            folder: folder.to_path_buf(),
            boxes: Arc::new(Boxes::new(folder.join("boxes"))),
            own,
            on: Mutex::default(),
        }
    }

    pub(super) fn set_own(&mut self, own: fn() -> PackResult<Own>) {
        self.own = own;
    }

    /// Removes what other devices left for a pack.
    pub(super) fn forget(&self, pack: &str) -> PackResult<()> {
        self.boxes.forget(pack)
    }

    fn switch(&self) -> MutexGuard<'_, Option<On>> {
        self.on.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn authority(&self, name: &str) -> PackResult<Authority> {
        Authority::load_or_create(&self.folder, name, now()).map_err(io)
    }

    /// The page that is on, if one is.
    pub fn shown(&self) -> Option<Shown> {
        let on = self.switch();
        let on = on.as_ref().filter(|on| !on.end.is_closed())?;
        let left = on.until.checked_duration_since(Instant::now())?;
        Some(Shown {
            pack: on.pack.clone(),
            origin: on.place.origin(),
            numeric: on.place.numeric(),
            seconds: left.as_secs(),
        })
    }

    /// Switches the page of one pack on, in place of any other.
    pub async fn start(&self, packs: &Arc<Packs>, pack: String, minutes: u64) -> PackResult<Shown> {
        if !(1..=MOST_MINUTES).contains(&minutes) {
            return Err(PackError::invalid("choose 1 to 120 minutes").at("minutes"));
        }
        packs.nearby_page(&pack)?;
        let own = (self.own)()?;
        self.stop();
        let mut found = None;
        for port in PORTS {
            if let Ok(listener) = tokio::net::TcpListener::bind((own.address, port)).await {
                found = Some((listener, port));
                break;
            }
        }
        let (listener, port) = found.ok_or_else(|| io("no port is free for the page"))?;
        let authority = self.authority(&own.name)?;
        let config = authority
            .server(&own.name, own.address, now())
            .map_err(io)?;
        let place = Place {
            name: own.name,
            address: own.address,
            port,
        };
        let (end, ended) = watch::channel(false);
        let site = Site::new(
            pack.clone(),
            place.clone(),
            Arc::clone(packs),
            Arc::clone(&self.boxes),
            authority.der().to_vec(),
            ended,
        );
        let length = Duration::from_secs(minutes * 60);
        *self.switch() = Some(On {
            pack,
            place,
            until: Instant::now() + length,
            end: end.clone(),
        });
        tasks::spawn_service("nearby-page", WorkClass::Maintenance, async move {
            let timer = async {
                tokio::time::sleep(length).await;
                end.send_replace(true);
                std::future::pending::<()>().await;
            };
            tokio::select! {
                () = site::serve(listener, config, site) => {}
                () = timer => {}
            }
        });
        self.shown().ok_or_else(|| io("the page did not start"))
    }

    pub fn stop(&self) {
        if let Some(on) = self.switch().take() {
            on.end.send_replace(true);
        }
    }

    /// Ends what belongs to a pack that is switched off or goes away.
    pub fn stop_pack(&self, pack: &str) {
        if self.shown().is_some_and(|shown| shown.pack == pack) {
            self.stop();
        }
    }
}

impl Drop for Nearby {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_names_become_addresses() {
        assert_eq!(
            local_name("Mac-Mini.local").as_deref(),
            Some("mac-mini.local")
        );
        assert_eq!(local_name("desk").as_deref(), Some("desk.local"));
        for name in ["", "-a", "a b", "컴퓨터", "localhost"] {
            assert_eq!(local_name(name), None, "{name}");
        }
    }
}
