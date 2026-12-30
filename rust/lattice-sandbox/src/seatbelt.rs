use std::path::{Path, PathBuf};

use lattice_base::sandbox_cmd::{
    is_loopback_host, seatbelt_loopback_port_rule, seatbelt_loopback_rules,
};
use lattice_harness_api::code::SandboxProfile;
use lattice_harness_api::security::NetworkPolicy;
use lattice_harness_api::{HarnessError, HarnessResult};

const SYSTEM_READ_ROOTS: &[&str] = &[
    "/usr/lib",
    "/usr/libexec",
    "/usr/share",
    "/usr/bin",
    "/bin",
    "/System",
    "/Library/Apple",
    "/private/var/db/dyld",
    "/private/var/db/timezone",
    "/private/etc",
];

const SYSTEM_EXEC_ROOTS: &[&str] = &["/usr/bin", "/bin", "/usr/libexec", "/System"];

const DEVICE_READ: &[&str] = &[
    "/dev/null",
    "/dev/zero",
    "/dev/random",
    "/dev/urandom",
    "/dev/tty",
];

const DEVICE_WRITE: &[&str] = &["/dev/null", "/dev/zero", "/dev/tty", "/dev/dtracehelper"];

const ROOT_LINKS: &[&str] = &["/", "/private", "/var", "/tmp", "/etc"];

pub fn ancestors(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for path in paths {
        for ancestor in path.ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() || ancestor == Path::new("/") {
                continue;
            }
            let owned = ancestor.to_path_buf();
            if !out.contains(&owned) {
                out.push(owned);
            }
        }
    }
    out
}

fn metadata_rule(readable: &[PathBuf], program: &Path) -> String {
    let mut anchors: Vec<PathBuf> = readable.to_vec();
    anchors.push(program.to_path_buf());
    let mut literal_paths: Vec<String> = ROOT_LINKS.iter().map(|p| (*p).to_string()).collect();
    for ancestor in ancestors(&anchors) {
        let text = ancestor.to_string_lossy().into_owned();
        if !literal_paths.contains(&text) {
            literal_paths.push(text);
        }
    }
    let literal_refs: Vec<&str> = literal_paths.iter().map(String::as_str).collect();
    format!(
        "(allow file-read-metadata{}{} (literal {}))\n",
        literals(&literal_refs),
        subpaths(readable),
        quote(&program.to_string_lossy())
    )
}

pub fn quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(c),
        }
    }
    out.push('"');
    out
}

pub fn canonical_roots(roots: &[String], kind: &str) -> HarnessResult<Vec<PathBuf>> {
    let mut out = Vec::new();
    for root in roots {
        if !Path::new(root).is_absolute() {
            return Err(HarnessError::invalid(format!(
                "{kind} root {root:?} must be absolute"
            )));
        }
        let canonical = Path::new(root)
            .canonicalize()
            .map_err(|e| HarnessError::not_found(format!("{kind} root {root}: {e}")))?;
        if canonical == Path::new("/") {
            return Err(HarnessError::denied(
                format!("{kind} root /"),
                "the filesystem root cannot be a sandbox root",
            ));
        }
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    Ok(out)
}

fn subpaths(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| format!(" (subpath {})", quote(&p.to_string_lossy())))
        .collect()
}

fn literals(paths: &[&str]) -> String {
    paths
        .iter()
        .map(|p| format!(" (literal {})", quote(p)))
        .collect()
}

pub fn network_rules(policy: &NetworkPolicy) -> HarnessResult<String> {
    network_rules_with_gateway_port(policy, None)
}

pub fn network_rules_with_gateway_port(
    policy: &NetworkPolicy,
    gateway_port: Option<u16>,
) -> HarnessResult<String> {
    match policy {
        NetworkPolicy::DenyAll => Ok(String::new()),
        NetworkPolicy::LoopbackOnly => Ok(seatbelt_loopback_rules().to_string()),
        NetworkPolicy::Allowlist { hosts } => {
            if hosts.iter().all(|h| is_loopback_host(h)) {
                Ok(seatbelt_loopback_rules().to_string())
            } else if let Some(port) = gateway_port.filter(|p| *p > 0) {
                Ok(seatbelt_loopback_port_rule(port))
            } else {
                Err(HarnessError::unsupported(
                    "seatbelt cannot enforce a host allowlist beyond loopback without a local egress gateway",
                ))
            }
        }
    }
}

pub fn render(profile: &SandboxProfile, program: &Path) -> HarnessResult<String> {
    render_with_gateway_port(profile, program, None)
}

pub fn render_with_gateway_port(
    profile: &SandboxProfile,
    program: &Path,
    gateway_port: Option<u16>,
) -> HarnessResult<String> {
    let read_roots = canonical_roots(&profile.read_roots, "read")?;
    let write_roots = canonical_roots(&profile.write_roots, "write")?;
    let program_path = program;
    let program = program.to_string_lossy().into_owned();
    let mut text = String::from("(version 1)\n(deny default)\n");
    text.push_str("(allow file-read-data (literal \"/\"))\n");
    text.push_str("(allow sysctl-read)\n");
    text.push_str("(allow signal (target same-sandbox))\n");
    text.push_str("(allow process-info* (target same-sandbox))\n");
    text.push_str("(allow ipc-posix-shm-read-data)\n");
    text.push_str(&format!(
        "(allow process-exec (literal {}))\n",
        quote(&program)
    ));
    if profile.allow_subprocess {
        text.push_str("(allow process-fork)\n");
        let mut exec_roots: Vec<PathBuf> = SYSTEM_EXEC_ROOTS.iter().map(PathBuf::from).collect();
        exec_roots.extend(read_roots.iter().cloned());
        text.push_str(&format!("(allow process-exec{})\n", subpaths(&exec_roots)));
    }
    let mut readable: Vec<PathBuf> = SYSTEM_READ_ROOTS.iter().map(PathBuf::from).collect();
    readable.extend(read_roots.iter().cloned());
    readable.extend(write_roots.iter().cloned());
    text.push_str(&metadata_rule(&readable, program_path));
    text.push_str(&format!(
        "(allow file-read*{} (literal {}){})\n",
        subpaths(&readable),
        quote(&program),
        literals(DEVICE_READ)
    ));
    if !write_roots.is_empty() {
        text.push_str(&format!("(allow file-write*{})\n", subpaths(&write_roots)));
    }
    text.push_str(&format!(
        "(allow file-write-data{})\n",
        literals(DEVICE_WRITE)
    ));
    text.push_str(&format!(
        "(allow file-ioctl{})\n",
        literals(&["/dev/tty", "/dev/dtracehelper"])
    ));
    text.push_str(&network_rules_with_gateway_port(
        &profile.network,
        gateway_port,
    )?);
    Ok(text)
}

pub fn stderr_violations(stderr: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in stderr.lines() {
        let trimmed = line.trim();
        let hit = trimmed.contains("Operation not permitted")
            || trimmed.starts_with("sandbox-exec:")
            || trimmed.contains("PermissionError: [Errno 1]")
            || trimmed.contains("EPERM");
        if hit && !out.iter().any(|seen| seen == trimmed) {
            out.push(trimmed.to_string());
        }
    }
    out
}

pub fn kernel_violations(log: &str, pid: u32) -> Vec<String> {
    let marker = format!("({pid}) deny");
    let mut out: Vec<String> = Vec::new();
    for line in log.lines() {
        let Some(index) = line.find(&marker) else {
            continue;
        };
        let start = line[..index].rfind(' ').map_or(0, |i| i + 1);
        let entry = line[start..].trim().to_string();
        if entry.contains("/dev/dtracehelper") || entry.contains("file-ioctl") {
            continue;
        }
        if !out.contains(&entry) {
            out.push(entry);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn non_loopback_allowlist_requires_gateway_port_and_pins_only_that_port() {
        let policy = NetworkPolicy::Allowlist {
            hosts: vec!["api.example.com".into()],
        };
        let err = network_rules(&policy).expect_err("must reject without gateway");
        assert!(err.to_string().contains("local egress gateway"));

        let zero_err =
            network_rules_with_gateway_port(&policy, Some(0)).expect_err("port 0 rejected");
        assert!(zero_err.to_string().contains("local egress gateway"));

        let pinned =
            network_rules_with_gateway_port(&policy, Some(54321)).expect("pinned to gateway port");
        assert_eq!(
            pinned,
            "(allow network-outbound (remote ip \"localhost:54321\"))\n"
        );
        assert!(!pinned.contains("localhost:*"));
    }
}
