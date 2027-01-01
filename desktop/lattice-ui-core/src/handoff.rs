//! Continues in the browser what this application cannot do.
//!
//! A security key signs for a name, never for an IP address, so the browser opens `localhost`.
//! The access link goes through a private file: a program's arguments are visible to other users.

use std::io::{Error, ErrorKind, Result, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use lattice_auth::install_token::LOCAL_TOKEN_QUERY;

use crate::discovery::Host;
use crate::routes::Route;

const PAGE: &str = "open-studio.html";

/// The screen of Web Studio on which a refused request can be approved.
pub fn studio_route(path: &str) -> Route {
    let under = |prefix: &str| path.starts_with(prefix);
    if under("/chat") {
        Route::Brain
    } else if under("/models/") || under("/engines/") {
        Route::Models
    } else if under("/workflows/") {
        Route::Workflows
    } else if under("/workspace/") {
        Route::Workspaces
    } else if under("/api/vault/") || under("/api/devices/") {
        Route::Settings
    } else {
        Route::Review
    }
}

/// The address of a screen of Web Studio, which pairs the browser on its way.
fn address(host: &Host, route: Route) -> Result<String> {
    let invalid = || {
        Error::new(
            ErrorKind::InvalidInput,
            "the address of the host is not valid",
        )
    };
    let mut url = host.origin.clone();
    url.set_host(Some("localhost")).map_err(|_| invalid())?;
    url.set_path("/app");
    if let Some(token) = &host.token {
        url.query_pairs_mut()
            .append_pair(LOCAL_TOKEN_QUERY, token.expose());
    }
    url.set_fragment(Some(&format!("/{}", route.path())));
    Ok(url.into())
}

fn page(address: &str) -> String {
    let address = address
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <meta http-equiv=\"refresh\" content=\"0;url={address}\"></head>\
         <body>Lattice AI…</body></html>"
    )
}

/// A page that leads the browser to Web Studio. Dropping it deletes the page, and the link in it.
#[derive(Debug)]
pub struct Handoff(PathBuf);

impl Handoff {
    pub fn prepare(dir: &Path, host: &Host, route: Route) -> Result<Self> {
        let address = address(host, route)?;
        lattice_auth::atomic::ensure_private_dir(dir);
        let mut file = tempfile::NamedTempFile::new_in(dir)?;
        file.write_all(page(&address).as_bytes())?;
        file.as_file().sync_all()?;
        let path = dir.join(PAGE);
        file.persist(&path).map_err(|error| error.error)?;
        Ok(Self(path))
    }

    /// Opens the page in the default browser.
    pub fn open(&self) -> Result<()> {
        let program = if cfg!(target_os = "macos") {
            "/usr/bin/open"
        } else if cfg!(windows) {
            "explorer.exe"
        } else {
            "xdg-open"
        };
        let mut opener = Command::new(program)
            .arg(&self.0)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        // WHY: explorer.exe reports a failure also when it opened the page, so its code says nothing.
        std::thread::spawn(move || opener.wait());
        Ok(())
    }
}

impl Drop for Handoff {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_security_key_gets_a_name_and_the_right_screen() {
        for (path, screen) in [
            ("/api/proposals/7/approve", "review"),
            ("/agent/resume", "review"),
            ("/permissions/approve/3", "review"),
            ("/models/anything/1", "models"),
            ("/chat", "brain"),
            ("/workflows/api/runs/1/steps/2/approve", "workflows"),
            ("/workspace/orgs/1/archive", "workspace-admin"),
            ("/api/vault/restore", "settings"),
            ("/api/devices/pairing/confirm", "settings"),
        ] {
            let host = Host::new("http://127.0.0.1:4831", Some("tok-1")).unwrap();
            assert_eq!(
                address(&host, studio_route(path)).unwrap(),
                format!("http://localhost:4831/app?lattice_token=tok-1#/{screen}")
            );
        }
    }

    #[test]
    fn the_link_is_private_and_goes_away() {
        let dir = tempfile::tempdir().unwrap();
        let host = Host::new("http://127.0.0.1:4831", Some("tok-1")).unwrap();
        let handoff = Handoff::prepare(dir.path(), &host, Route::Review).unwrap();
        let path = dir.path().join(PAGE);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("url=http://localhost:4831/app?lattice_token=tok-1#/review"));
        assert!(text.contains("no-referrer"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        drop(handoff);
        assert!(!path.exists());
    }
}
