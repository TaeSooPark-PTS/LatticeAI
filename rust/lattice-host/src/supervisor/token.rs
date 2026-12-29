use std::fmt;
use std::sync::Arc;

use super::command::HostProbe;

pub const WORKER_TOKEN_ENV: &str = "LATTICEAI_WORKER_TOKEN";
pub const WORKER_PORT_ENV: &str = "LATTICEAI_WORKER_PORT";
pub const WORKER_HOST_PID_ENV: &str = "LATTICEAI_WORKER_HOST_PID";

#[derive(Clone, PartialEq, Eq)]
pub struct WorkerToken(Arc<str>);

impl fmt::Debug for WorkerToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("WorkerToken([redacted])")
    }
}

impl WorkerToken {
    pub fn generate() -> Result<Self, getrandom::Error> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes)?;
        let hex = bytes
            .iter()
            .fold(String::with_capacity(64), |mut out, byte| {
                use std::fmt::Write as _;
                let _ = write!(out, "{byte:02x}");
                out
            });
        Ok(Self(hex.into()))
    }

    pub fn from_value(value: &str) -> Option<Self> {
        let trimmed = value.trim();
        (!trimmed.is_empty()).then(|| Self(trimmed.into()))
    }

    pub fn resolve(probe: &dyn HostProbe) -> Result<Self, getrandom::Error> {
        match probe
            .env_var(WORKER_TOKEN_ENV)
            .as_deref()
            .and_then(Self::from_value)
        {
            Some(inherited) => Ok(inherited),
            None => Self::generate(),
        }
    }

    pub fn expose(&self) -> &str {
        &self.0
    }

    pub fn shared(&self) -> Arc<str> {
        Arc::clone(&self.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::supervisor::StaticProbe;

    #[test]
    fn a_generated_token_is_long_random_and_redacted() {
        let first = WorkerToken::generate().unwrap();
        let second = WorkerToken::generate().unwrap();
        assert_ne!(first, second);
        assert_eq!(first.expose().len(), 64);
        assert!(first.expose().bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(format!("{first:?}"), "WorkerToken([redacted])");
        assert_eq!(first.shared().as_ref(), first.expose());
    }

    #[test]
    fn an_inherited_token_is_reused_and_a_blank_one_is_not() {
        let probe = StaticProbe::new().with_env(WORKER_TOKEN_ENV, " fronted ");
        assert_eq!(WorkerToken::resolve(&probe).unwrap().expose(), "fronted");
        let blank = StaticProbe::new().with_env(WORKER_TOKEN_ENV, "  ");
        assert_eq!(WorkerToken::resolve(&blank).unwrap().expose().len(), 64);
        assert!(WorkerToken::from_value("").is_none());
    }
}
