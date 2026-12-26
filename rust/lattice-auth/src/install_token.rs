use std::fmt;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use axum::http::HeaderMap;

use crate::cookies::cookie_value;
use crate::enterprise::constant_time_eq;

pub const INSTALL_TOKEN_FILE: &str = "install_token";
pub const LOCAL_TOKEN_ENV: &str = "LATTICEAI_LOCAL_TOKEN";
pub const LOCAL_TOKEN_COOKIE: &str = "lattice_local";
pub const LOCAL_TOKEN_HEADER: &str = "x-lattice-token";
pub const LOCAL_TOKEN_QUERY: &str = "lattice_token";
/// Asks for a page that opens the app itself instead of a redirect. The web view of the desktop
/// app drops a strict cookie from a redirect that its own start page leads to.
pub const LOCAL_WINDOW_QUERY: &str = "lattice_window";
pub const LOCAL_TOKEN_COOKIE_MAX_AGE: i64 = 60 * 60 * 24 * 365;

const MIN_TOKEN_LEN: usize = 32;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalTokenPolicy {
    Off,
    Required,
}

impl LocalTokenPolicy {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "required" | "require" | "on" | "1" | "true" | "yes" => Some(Self::Required),
            "off" | "0" | "false" | "no" | "disabled" => Some(Self::Off),
            _ => None,
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Required => "required",
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct InstallToken {
    value: String,
    path: PathBuf,
}

impl fmt::Debug for InstallToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("InstallToken")
            .field("path", &self.path)
            .field("value", &"[redacted]")
            .finish()
    }
}

fn well_formed(candidate: &str) -> bool {
    candidate.len() >= MIN_TOKEN_LEN
        && candidate
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

fn write_new(path: &Path, value: &str, replace: bool) -> std::io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    crate::atomic::ensure_private_dir(parent);
    let mut temp = tempfile::NamedTempFile::new_in(parent)?;
    temp.write_all(value.as_bytes())?;
    temp.as_file().sync_all()?;
    if replace {
        temp.persist(path).map_err(|err| err.error)?;
    } else {
        temp.persist_noclobber(path).map_err(|err| err.error)?;
    }
    Ok(())
}

impl InstallToken {
    pub fn load_or_create(data_dir: &Path) -> std::io::Result<Self> {
        let path = data_dir.join(INSTALL_TOKEN_FILE);
        for _ in 0..2 {
            match std::fs::read_to_string(&path) {
                Ok(text) if well_formed(text.trim()) => {
                    return Ok(Self {
                        value: text.trim().to_string(),
                        path,
                    });
                }
                Ok(_) => return Self::issue(&path, true),
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    match Self::issue(&path, false) {
                        Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                        other => return other,
                    }
                }
                Err(error) => return Err(error),
            }
        }
        Err(std::io::Error::other(
            "the install token kept changing while it was being read",
        ))
    }

    fn issue(path: &Path, replace: bool) -> std::io::Result<Self> {
        let value = crate::sessions::new_token();
        write_new(path, &value, replace)?;
        Ok(Self {
            value,
            path: path.to_path_buf(),
        })
    }

    pub fn rotate(&self) -> std::io::Result<Self> {
        Self::issue(&self.path, true)
    }

    pub fn expose(&self) -> &str {
        &self.value
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn matches(&self, candidate: &str) -> bool {
        let candidate = candidate.trim();
        !candidate.is_empty() && constant_time_eq(candidate.as_bytes(), self.value.as_bytes())
    }

    pub fn presented_by(&self, headers: &HeaderMap) -> bool {
        let read = |name: &str| headers.get(name).and_then(|value| value.to_str().ok());
        if let Some(rest) = read("authorization").and_then(|value| {
            let trimmed = value.trim();
            (trimmed.len() > 7 && trimmed[..7].eq_ignore_ascii_case("bearer "))
                .then(|| &trimmed[7..])
        }) {
            if self.matches(rest) {
                return true;
            }
        }
        if read(LOCAL_TOKEN_HEADER).is_some_and(|value| self.matches(value)) {
            return true;
        }
        cookie_value(read("cookie"), LOCAL_TOKEN_COOKIE).is_some_and(|value| self.matches(&value))
    }

    pub fn cookie(&self, secure: bool) -> String {
        format!(
            "{LOCAL_TOKEN_COOKIE}={}; HttpOnly; Max-Age={LOCAL_TOKEN_COOKIE_MAX_AGE}; Path=/; SameSite=Strict{}",
            self.value,
            if secure { "; Secure" } else { "" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn headers(pairs: &[(&str, &str)]) -> HeaderMap {
        let mut map = HeaderMap::new();
        for (name, value) in pairs {
            map.insert(
                axum::http::HeaderName::from_bytes(name.as_bytes()).unwrap(),
                value.parse().unwrap(),
            );
        }
        map
    }

    #[test]
    fn the_policy_parses_the_documented_spellings() {
        for raw in ["required", "REQUIRE", " on ", "1", "true", "yes"] {
            assert_eq!(
                LocalTokenPolicy::parse(raw),
                Some(LocalTokenPolicy::Required)
            );
        }
        for raw in ["off", "0", "false", "no", "Disabled"] {
            assert_eq!(LocalTokenPolicy::parse(raw), Some(LocalTokenPolicy::Off));
        }
        assert_eq!(LocalTokenPolicy::parse("maybe"), None);
        assert_eq!(LocalTokenPolicy::Required.as_str(), "required");
        assert_eq!(LocalTokenPolicy::Off.as_str(), "off");
    }

    #[test]
    fn the_token_is_created_once_privately_and_then_reused() {
        let dir = tempfile::tempdir().unwrap();
        let first = InstallToken::load_or_create(dir.path()).unwrap();
        let again = InstallToken::load_or_create(dir.path()).unwrap();
        assert_eq!(first, again);
        assert!(well_formed(first.expose()));
        assert_eq!(first.path(), dir.path().join(INSTALL_TOKEN_FILE));
        assert!(!format!("{first:?}").contains(first.expose()));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(first.path())
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn a_damaged_token_file_is_replaced_and_rotation_changes_the_value() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(INSTALL_TOKEN_FILE), "short").unwrap();
        let token = InstallToken::load_or_create(dir.path()).unwrap();
        assert!(well_formed(token.expose()));
        let rotated = token.rotate().unwrap();
        assert_ne!(rotated.expose(), token.expose());
        let reread = InstallToken::load_or_create(dir.path()).unwrap();
        assert_eq!(reread, rotated);
    }

    #[test]
    fn an_unreadable_token_location_is_an_error_not_a_default() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir(dir.path().join(INSTALL_TOKEN_FILE)).unwrap();
        assert!(InstallToken::load_or_create(dir.path()).is_err());
    }

    #[test]
    fn the_token_is_accepted_from_bearer_header_or_cookie_only_when_it_matches() {
        let dir = tempfile::tempdir().unwrap();
        let token = InstallToken::load_or_create(dir.path()).unwrap();
        let value = token.expose().to_string();
        assert!(token.presented_by(&headers(&[("authorization", &format!("Bearer {value}"))])));
        assert!(token.presented_by(&headers(&[(
            "authorization",
            &format!("bearer   {value} ")
        )])));
        assert!(token.presented_by(&headers(&[(LOCAL_TOKEN_HEADER, &value)])));
        assert!(token.presented_by(&headers(&[(
            "cookie",
            &format!("a=1; {LOCAL_TOKEN_COOKIE}={value}")
        )])));
        assert!(!token.presented_by(&headers(&[("authorization", "Bearer wrong")])));
        assert!(!token.presented_by(&headers(&[("authorization", "Bearer")])));
        assert!(!token.presented_by(&headers(&[(LOCAL_TOKEN_HEADER, "")])));
        assert!(!token.presented_by(&headers(&[(
            "cookie",
            &format!("{LOCAL_TOKEN_COOKIE}=nope")
        )])));
        assert!(!token.presented_by(&HeaderMap::new()));
        assert!(!token.matches("   "));
    }

    #[test]
    fn the_cookie_is_strict_http_only_and_optionally_secure() {
        let dir = tempfile::tempdir().unwrap();
        let token = InstallToken::load_or_create(dir.path()).unwrap();
        let plain = token.cookie(false);
        assert!(plain.starts_with(&format!("{LOCAL_TOKEN_COOKIE}={}", token.expose())));
        assert!(plain.contains("HttpOnly"));
        assert!(plain.contains("SameSite=Strict"));
        assert!(!plain.contains("Secure"));
        assert!(token.cookie(true).ends_with("; Secure"));
    }
}
