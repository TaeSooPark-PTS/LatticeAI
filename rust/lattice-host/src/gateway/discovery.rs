use std::fmt;
use std::io::Write;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use lattice_auth::install_token::LOCAL_TOKEN_QUERY;
use lattice_auth::{AuthState, LocalTokenPolicy};
use serde::{Deserialize, Serialize};

pub const DISCOVERY_ENV: &str = "LATTICEAI_HOST_DISCOVERY";
pub const DISCOVERY_FILE: &str = "host.json";
pub const DISCOVERY_SCHEMA: &str = "lattice.host.v1";

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostDiscovery {
    pub schema: String,
    pub origin: String,
    pub port: u16,
    #[serde(default)]
    pub token: Option<String>,
    pub token_policy: String,
    pub pid: u32,
    pub version: String,
    pub data_dir: String,
}

impl fmt::Debug for HostDiscovery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HostDiscovery")
            .field("origin", &self.origin)
            .field("port", &self.port)
            .field("token", &self.token.as_ref().map(|_| "[redacted]"))
            .field("token_policy", &self.token_policy)
            .field("pid", &self.pid)
            .field("version", &self.version)
            .finish()
    }
}

impl HostDiscovery {
    pub fn for_bound(addr: SocketAddr, auth: Option<&AuthState>) -> Self {
        let host = if addr.ip().is_unspecified() || addr.ip().is_loopback() {
            "127.0.0.1".to_string()
        } else if addr.is_ipv6() {
            format!("[{}]", addr.ip())
        } else {
            addr.ip().to_string()
        };
        let policy = auth.map_or(LocalTokenPolicy::Off, AuthState::local_token_policy);
        let token = auth
            .filter(|auth| auth.trusted_local_owner())
            .and_then(|auth| auth.ensure_install_token().ok())
            .map(|token| token.expose().to_string());
        Self {
            schema: DISCOVERY_SCHEMA.into(),
            origin: format!("http://{host}:{}", addr.port()),
            port: addr.port(),
            token,
            token_policy: policy.as_str().into(),
            pid: std::process::id(),
            version: crate::VERSION.into(),
            data_dir: auth
                .map(|auth| auth.config().data_dir.display().to_string())
                .unwrap_or_default(),
        }
    }

    pub fn app_url(&self) -> String {
        match &self.token {
            Some(token) => format!("{}/app?{LOCAL_TOKEN_QUERY}={token}", self.origin),
            None => format!("{}/app", self.origin),
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    ["HOME", "USERPROFILE"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .find(|path| !path.as_os_str().is_empty())
}

pub fn discovery_path() -> Option<PathBuf> {
    if let Some(explicit) = std::env::var_os(DISCOVERY_ENV).filter(|value| !value.is_empty()) {
        return Some(PathBuf::from(explicit));
    }
    home_dir().map(|home| {
        home.join(lattice_base::paths::DEFAULT_DATA_DIR_NAME)
            .join(DISCOVERY_FILE)
    })
}

pub fn write(path: &Path, record: &HostDiscovery) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    lattice_auth::atomic::ensure_private_dir(parent);
    let body = serde_json::to_vec_pretty(record).map_err(std::io::Error::other)?;
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(&body)?;
    temp.as_file().sync_all()?;
    temp.persist(path).map_err(|err| err.error)?;
    Ok(())
}

pub fn read(path: &Path) -> Option<HostDiscovery> {
    let text = std::fs::read_to_string(path).ok()?;
    serde_json::from_str::<HostDiscovery>(&text)
        .ok()
        .filter(|record| record.schema == DISCOVERY_SCHEMA)
}

pub fn retract(path: &Path, pid: u32) -> bool {
    match read(path) {
        Some(record) if record.pid == pid => std::fs::remove_file(path).is_ok(),
        _ => false,
    }
}

#[derive(Debug)]
pub struct Publication {
    path: PathBuf,
    pid: u32,
}

impl Publication {
    pub fn publish(path: PathBuf, record: &HostDiscovery) -> std::io::Result<Self> {
        write(&path, record)?;
        Ok(Self {
            path,
            pid: record.pid,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Publication {
    fn drop(&mut self) {
        retract(&self.path, self.pid);
    }
}

pub fn publish(addr: SocketAddr, auth: Option<&AuthState>) -> std::io::Result<Publication> {
    let path = discovery_path()
        .ok_or_else(|| std::io::Error::other("no home directory for ~/.ltcai/host.json"))?;
    Publication::publish(path, &HostDiscovery::for_bound(addr, auth))
}

#[cfg(test)]
mod tests {
    use super::*;
    use lattice_auth::AuthConfig;
    use std::sync::Arc;

    fn auth(dir: &Path, policy: Option<LocalTokenPolicy>) -> Arc<AuthState> {
        AuthState::new(AuthConfig {
            data_dir: dir.to_path_buf(),
            require_auth: false,
            local_token: policy,
            ..AuthConfig::default()
        })
    }

    #[test]
    fn the_record_names_a_loopback_origin_and_the_install_token() {
        let dir = tempfile::tempdir().unwrap();
        let state = auth(dir.path(), Some(LocalTokenPolicy::Required));
        let record = HostDiscovery::for_bound("0.0.0.0:4825".parse().unwrap(), Some(&state));
        assert_eq!(record.origin, "http://127.0.0.1:4825");
        assert_eq!(record.port, 4825);
        assert_eq!(record.token_policy, "required");
        let token = state.install_token().unwrap();
        assert_eq!(record.token.as_deref(), Some(token.expose()));
        assert_eq!(
            record.app_url(),
            format!("http://127.0.0.1:4825/app?lattice_token={}", token.expose())
        );
        assert!(!format!("{record:?}").contains(token.expose()));
        assert_eq!(record.pid, std::process::id());

        let v6 = HostDiscovery::for_bound("[fd00::1]:4825".parse().unwrap(), None);
        assert_eq!(v6.origin, "http://[fd00::1]:4825");
        assert_eq!(v6.token, None);
        assert_eq!(v6.token_policy, "off");
        assert_eq!(v6.app_url(), "http://[fd00::1]:4825/app");
        let v4 = HostDiscovery::for_bound("10.0.0.2:9000".parse().unwrap(), None);
        assert_eq!(v4.origin, "http://10.0.0.2:9000");
    }

    #[test]
    fn a_multi_user_host_publishes_no_token() {
        let dir = tempfile::tempdir().unwrap();
        let state = AuthState::new(AuthConfig {
            data_dir: dir.path().to_path_buf(),
            require_auth: true,
            ..AuthConfig::default()
        });
        let record = HostDiscovery::for_bound("127.0.0.1:4825".parse().unwrap(), Some(&state));
        assert_eq!(record.token, None);
    }

    #[test]
    fn the_file_is_private_round_trips_and_is_retracted_only_by_its_owner() {
        let dir = tempfile::tempdir().unwrap();
        let state = auth(dir.path(), None);
        let path = dir.path().join("nested").join(DISCOVERY_FILE);
        let record = HostDiscovery::for_bound("127.0.0.1:4830".parse().unwrap(), Some(&state));
        assert!(
            record.token.is_some(),
            "the token is published even before it is enforced"
        );
        {
            let publication = Publication::publish(path.clone(), &record).unwrap();
            assert_eq!(publication.path(), path);
            assert_eq!(read(&path), Some(record.clone()));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&path).unwrap().permissions().mode();
                assert_eq!(mode & 0o777, 0o600);
            }
            let mut other = record.clone();
            other.pid += 1;
            assert!(!retract(&path, other.pid));
            assert!(path.exists());
        }
        assert!(!path.exists(), "dropping the publication retracts it");

        std::fs::write(&path, "{\"schema\":\"other\"}").unwrap();
        assert_eq!(read(&path), None);
        assert!(!retract(&path, record.pid));
        assert_eq!(read(&dir.path().join("missing.json")), None);
    }

    #[test]
    fn the_discovery_path_honours_the_override() {
        let default = discovery_path();
        if let Some(path) = &default {
            assert!(
                path.ends_with(Path::new(".ltcai").join(DISCOVERY_FILE))
                    || std::env::var_os(DISCOVERY_ENV).is_some()
            );
        }
    }
}
