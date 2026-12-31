use std::path::{Component, Path, PathBuf};

use lattice_base::sandbox_cmd::{
    is_loopback_host, resolve_read_only_model_roots, seatbelt_loopback_port_rule,
    seatbelt_loopback_rules, validate_external_model_path, ExternalModelRootsConfig,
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
        let path = Path::new(root);
        if !path.is_absolute() {
            return Err(HarnessError::invalid(format!(
                "{kind} root {root:?} must be absolute"
            )));
        }
        if path
            .components()
            .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(HarnessError::invalid(format!(
                "{kind} root {root:?} must not contain '..'"
            )));
        }
        let canonical = path
            .canonicalize()
            .map_err(|e| HarnessError::not_found(format!("{kind} root {root}: {e}")))?;
        if canonical.parent().is_none() {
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

pub fn validated_external_model_roots(
    requested: &[String],
    policy: &ExternalModelRootsConfig,
) -> HarnessResult<Vec<PathBuf>> {
    if requested.is_empty() {
        return Ok(Vec::new());
    }
    let allowed = resolve_read_only_model_roots(policy);
    let mut out = Vec::new();
    for raw in requested {
        let path = Path::new(raw);
        if !path.is_absolute()
            || path
                .components()
                .any(|component| matches!(component, Component::ParentDir))
        {
            return Err(HarnessError::invalid(format!(
                "external model root {raw:?} must be an absolute path without '..'"
            )));
        }
        let canonical = validate_external_model_path(path, &allowed)
            .map_err(|reason| HarnessError::denied(format!("external model root {raw}"), reason))?;
        if !canonical.is_dir() {
            return Err(HarnessError::invalid(format!(
                "external model root {raw:?} must be a directory"
            )));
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
    render_with_model_roots(
        profile,
        program,
        gateway_port,
        &[],
        &ExternalModelRootsConfig::default(),
    )
}

pub fn render_with_model_roots(
    profile: &SandboxProfile,
    program: &Path,
    gateway_port: Option<u16>,
    external_model_roots: &[String],
    model_policy: &ExternalModelRootsConfig,
) -> HarnessResult<String> {
    let read_roots = canonical_roots(&profile.read_roots, "read")?;
    let write_roots = canonical_roots(&profile.write_roots, "write")?;
    let model_roots = validated_external_model_roots(external_model_roots, model_policy)?;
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
    for root in model_roots {
        if !readable.contains(&root) {
            readable.push(root);
        }
    }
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

    #[test]
    fn external_model_roots_are_read_only_and_reject_escapes_and_non_opted_in_downloads() {
        let dir = tempfile::tempdir().expect("dir");
        let work = dir.path().join("work");
        let home = dir.path().join("home");
        let lmstudio = home.join(".lmstudio").join("models").join("qwen");
        let custom = dir.path().join("custom_models").join("llama");
        let downloads = home.join("Downloads").join("local_model");
        let outside = dir.path().join("outside");
        for path in [&work, &lmstudio, &custom, &downloads, &outside] {
            std::fs::create_dir_all(path).expect("mkdir");
        }
        let policy = ExternalModelRootsConfig {
            home_dir: Some(home.clone()),
            custom_dirs: vec![dir.path().join("custom_models")],
            include_downloads: false,
            ..ExternalModelRootsConfig::default()
        };
        let profile = SandboxProfile::workspace_default(work.to_string_lossy().into_owned());
        let rendered = render_with_model_roots(
            &profile,
            Path::new("/usr/bin/true"),
            None,
            &[
                lmstudio.to_string_lossy().into_owned(),
                custom.to_string_lossy().into_owned(),
            ],
            &policy,
        )
        .expect("allowed external roots");

        let lmstudio_canon = lmstudio.canonicalize().expect("canon");
        let custom_canon = custom.canonicalize().expect("canon");
        let read_line = rendered
            .lines()
            .find(|line| line.starts_with("(allow file-read*"))
            .expect("read line");
        let write_line = rendered
            .lines()
            .find(|line| line.starts_with("(allow file-write*"))
            .expect("write line");
        let exec_lines: Vec<&str> = rendered
            .lines()
            .filter(|line| line.starts_with("(allow process-exec"))
            .collect();

        for canon in [&lmstudio_canon, &custom_canon] {
            let token = format!("(subpath {})", quote(&canon.to_string_lossy()));
            assert!(read_line.contains(&token), "{read_line}");
            assert!(!write_line.contains(&token), "{write_line}");
            for exec_line in &exec_lines {
                assert!(!exec_line.contains(&token), "{exec_line}");
            }
        }

        let outside_err = render_with_model_roots(
            &profile,
            Path::new("/usr/bin/true"),
            None,
            &[outside.to_string_lossy().into_owned()],
            &policy,
        )
        .expect_err("outside path rejected");
        assert!(matches!(outside_err, HarnessError::PolicyDenied { .. }));

        let dl_err = render_with_model_roots(
            &profile,
            Path::new("/usr/bin/true"),
            None,
            &[downloads.to_string_lossy().into_owned()],
            &policy,
        )
        .expect_err("downloads rejected without opt-in");
        assert!(matches!(dl_err, HarnessError::PolicyDenied { .. }));

        let traversal = custom.join("..").join("..").join("outside");
        let traversal_err = render_with_model_roots(
            &profile,
            Path::new("/usr/bin/true"),
            None,
            &[traversal.to_string_lossy().into_owned()],
            &policy,
        )
        .expect_err("traversal rejected");
        assert!(matches!(traversal_err, HarnessError::InvalidInput { .. }));

        #[cfg(unix)]
        {
            let escape_link = custom.join("escape");
            std::os::unix::fs::symlink(&outside, &escape_link).expect("symlink");
            let link_err = render_with_model_roots(
                &profile,
                Path::new("/usr/bin/true"),
                None,
                &[escape_link.to_string_lossy().into_owned()],
                &policy,
            )
            .expect_err("symlink escape rejected");
            assert!(matches!(link_err, HarnessError::PolicyDenied { .. }));
        }

        let mut opted_in = policy;
        opted_in.include_downloads = true;
        let with_dl = render_with_model_roots(
            &profile,
            Path::new("/usr/bin/true"),
            None,
            &[downloads.to_string_lossy().into_owned()],
            &opted_in,
        )
        .expect("downloads allowed when opted in");
        let dl_canon = downloads.canonicalize().expect("canon");
        let dl_token = format!("(subpath {})", quote(&dl_canon.to_string_lossy()));
        let dl_read = with_dl
            .lines()
            .find(|line| line.starts_with("(allow file-read*"))
            .expect("read line");
        let dl_write = with_dl
            .lines()
            .find(|line| line.starts_with("(allow file-write*"))
            .expect("write line");
        assert!(dl_read.contains(&dl_token));
        assert!(!dl_write.contains(&dl_token));
    }

    #[test]
    fn canonical_roots_rejects_parent_traversal_and_filesystem_root() {
        let dir = tempfile::tempdir().expect("dir");
        let nested = dir.path().join("a").join("b");
        std::fs::create_dir_all(&nested).expect("mkdir");
        let traversal = nested.join("..").to_string_lossy().into_owned();
        assert!(matches!(
            canonical_roots(&[traversal], "read"),
            Err(HarnessError::InvalidInput { .. })
        ));
        let fs_root = dir
            .path()
            .ancestors()
            .last()
            .expect("filesystem root")
            .to_string_lossy()
            .into_owned();
        assert!(matches!(
            canonical_roots(&[fs_root], "read"),
            Err(HarnessError::PolicyDenied { .. })
        ));
    }
}
