//! Approvals. Debugging starts only with a [`Permit`], and only the owner's answer makes one.

use std::time::{Duration, Instant};

use lattice_pack_sdk::{EffectRequest, ErrorCode, Host, PackError, PackResult, Request};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::target::Target;

pub const LAUNCH: &str = "debug.launch";
pub const ATTACH: &str = "debug.attach";
pub const CONTROL: &str = "debug.control";
pub const WRITE: &str = "debug.write";

/// Longest time that one approval of a session lasts.
const LONGEST: Duration = Duration::from_secs(15 * 60);

/// What an approval is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    /// The program that the owner gave, started in the sandbox.
    Launch { sha256: String },
    /// A program that already runs.
    Attach(Target),
    /// A debug adapter that the owner started and that waits on this port of this computer.
    Connect { port: u16 },
}

/// The owner's yes to one debugging session. The fields are private and there is no other way to
/// make one, so code that takes a permit cannot run without that yes.
#[derive(Debug)]
pub struct Permit {
    subject: Subject,
    grant: String,
    until: Instant,
}

fn ask(
    host: &dyn Host,
    request: &Request,
    kind: &str,
    summary: String,
    payload: Value,
) -> PackResult<(String, Instant)> {
    let asked = Instant::now();
    let grant = host.authorize(&EffectRequest {
        kind: kind.to_owned(),
        summary,
        payload,
    })?;
    let lasts = Duration::from_millis(grant.expires_at_ms.saturating_sub(request.now_ms));
    let until = asked + lasts.min(LONGEST);
    if grant.id.is_empty() || lasts.is_zero() {
        return Err(PackError::denied("the approval has already ended"));
    }
    Ok((grant.id, until))
}

impl Permit {
    pub fn to_launch(
        host: &dyn Host,
        request: &Request,
        name: &str,
        sha256: &str,
    ) -> PackResult<Self> {
        let (grant, until) = ask(
            host,
            request,
            LAUNCH,
            format!("Run {name} under a debugger, in a sandbox without network"),
            json!({"program": name, "sha256": sha256}),
        )?;
        Ok(Self {
            subject: Subject::Launch {
                sha256: sha256.to_owned(),
            },
            grant,
            until,
        })
    }

    pub fn to_attach(host: &dyn Host, request: &Request, target: Target) -> PackResult<Self> {
        let (grant, until) = ask(
            host,
            request,
            ATTACH,
            format!(
                "Look into the running program {} ({}). It stands still meanwhile.",
                target.name, target.pid
            ),
            json!({"pid": target.pid, "program": target.program, "started": target.started}),
        )?;
        Ok(Self {
            subject: Subject::Attach(target),
            grant,
            until,
        })
    }

    pub fn to_connect(host: &dyn Host, request: &Request, port: u16) -> PackResult<Self> {
        let (grant, until) = ask(
            host,
            request,
            ATTACH,
            format!("Look into the program behind the debug port {port} of this computer"),
            json!({"port": port}),
        )?;
        Ok(Self {
            subject: Subject::Connect { port },
            grant,
            until,
        })
    }

    /// What was approved, while the approval lasts.
    pub fn subject(&self) -> PackResult<&Subject> {
        if Instant::now() >= self.until {
            return Err(PackError::denied("the approval of this session has ended"));
        }
        Ok(&self.subject)
    }

    pub fn seconds_left(&self) -> u64 {
        self.until
            .saturating_duration_since(Instant::now())
            .as_secs()
    }

    pub fn grant(&self) -> &str {
        &self.grant
    }
}

/// Asks for one step inside an approved session, such as going on or changing a variable.
pub fn ask_for_step(
    host: &dyn Host,
    request: &Request,
    permit: &Permit,
    kind: &str,
    summary: String,
    mut payload: Value,
) -> PackResult<()> {
    payload["session_grant"] = json!(permit.grant());
    ask(host, request, kind, summary, payload).map(|_| ())
}

/// The secret that names a session. Whoever has it may read the session, so only its digest is
/// kept.
#[derive(PartialEq, Eq)]
pub struct TokenDigest([u8; 32]);

/// Makes a new token, and the digest to keep.
pub fn new_token() -> PackResult<(String, TokenDigest)> {
    let mut random = [0_u8; 32];
    getrandom::fill(&mut random).map_err(|error| {
        PackError::new(
            ErrorCode::Unavailable,
            format!("no random numbers: {error}"),
        )
    })?;
    let token: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let digest = digest(&token);
    Ok((token, digest))
}

/// Digest of a token that someone presents. Comparing digests tells nothing about the token.
pub fn digest(token: &str) -> TokenDigest {
    TokenDigest(Sha256::digest(token.as_bytes()).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_long_and_never_the_same() -> PackResult<()> {
        let (first, kept) = new_token()?;
        let (second, _) = new_token()?;
        assert_eq!(first.len(), 64);
        assert_ne!(first, second);
        assert!(digest(&first) == kept && digest(&second) != kept);
        Ok(())
    }
}
