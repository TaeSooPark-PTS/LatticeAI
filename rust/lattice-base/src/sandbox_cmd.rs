use std::path::{Component, Path, PathBuf};
use std::process::Command;

use serde::Deserialize;

const LOOPBACK_HOSTS: &[&str] = &["localhost", "127.0.0.1", "::1"];

pub const MODEL_DIRS_ENV: &str = "LATTICEAI_MODEL_DIRS";
pub const ALLOW_DOWNLOADS_MODELS_ENV: &str = "LATTICEAI_ALLOW_DOWNLOADS_MODELS";
pub const DISCOVERY_SETTINGS_FILE: &str = "local_model_discovery.json";
pub const LMSTUDIO_MODEL_REL_DIRS: &[&str] = &[".lmstudio/models", ".cache/lm-studio/models"];

pub fn sandbox_exec_path() -> &'static Path {
    Path::new("/usr/bin/sandbox-exec")
}

pub fn bwrap_path() -> &'static Path {
    Path::new("/usr/bin/bwrap")
}

pub fn is_loopback_host(host_spec: &str) -> bool {
    let trimmed = host_spec.trim();
    if trimmed.is_empty() {
        return false;
    }
    let host = if let Some(rest) = trimmed.strip_prefix('[') {
        match rest.split_once(']') {
            Some((addr, tail)) if tail.is_empty() || tail.starts_with(':') => addr,
            _ => return false,
        }
    } else if trimmed.matches(':').count() == 1 {
        trimmed.split_once(':').map_or(trimmed, |(h, _)| h)
    } else {
        trimmed
    };
    let lower = host.trim_end_matches('.').to_ascii_lowercase();
    LOOPBACK_HOSTS.contains(&lower.as_str())
}

pub fn seatbelt_loopback_rules() -> &'static str {
    concat!(
        "(allow network-outbound (remote ip \"localhost:*\"))\n",
        "(allow network-inbound (local ip \"localhost:*\"))\n",
        "(allow network-bind (local ip \"localhost:*\"))\n"
    )
}

pub fn seatbelt_loopback_port_rule(port: u16) -> String {
    format!("(allow network-outbound (remote ip \"localhost:{port}\"))\n")
}

pub fn seatbelt_command(
    executable: &Path,
    profile: &str,
    params: &[(&str, &str)],
    program: &Path,
) -> Command {
    let mut command = Command::new(executable);
    for (key, value) in params {
        command.arg("-D").arg(format!("{key}={value}"));
    }
    command.arg("-p").arg(profile).arg(program);
    command
}

pub fn bwrap_base_args(clear_env: bool) -> Vec<String> {
    let mut args: Vec<String> = [
        "--unshare-all",
        "--die-with-parent",
        "--new-session",
        "--proc",
        "/proc",
        "--dev",
        "/dev",
        "--tmpfs",
        "/tmp",
    ]
    .iter()
    .map(|arg| (*arg).to_string())
    .collect();
    if clear_env {
        args.push("--clearenv".to_string());
    }
    args
}

pub fn bwrap_command(executable: &Path, args: &[String]) -> Command {
    let mut command = Command::new(executable);
    command.args(args);
    command
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExternalModelRootsConfig {
    pub home_dir: Option<PathBuf>,
    pub data_dir: Option<PathBuf>,
    pub hf_home: Option<PathBuf>,
    pub hf_hub_cache: Option<PathBuf>,
    pub custom_dirs: Vec<PathBuf>,
    pub include_downloads: bool,
}

#[derive(Debug, Default, Deserialize)]
struct DiscoverySettingsFile {
    #[serde(default)]
    custom_dirs: Vec<String>,
    #[serde(default)]
    include_downloads: bool,
}

fn is_truthy_env(raw: Option<&str>) -> bool {
    raw.is_some_and(|value| {
        matches!(
            value.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn expand_home(raw: &str, home: Option<&Path>) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(home_dir) = home {
        if trimmed == "~" {
            return home_dir.to_path_buf();
        }
        if let Some(rest) = trimmed
            .strip_prefix("~/")
            .or_else(|| trimmed.strip_prefix("~\\"))
        {
            return home_dir.join(rest);
        }
    }
    PathBuf::from(trimmed)
}

fn has_parent_traversal(path: &Path) -> bool {
    path.components()
        .any(|component| matches!(component, Component::ParentDir))
}

fn is_filesystem_root(path: &Path) -> bool {
    path.parent().is_none()
}

fn load_discovery_settings(data_dir: Option<&Path>, home: Option<&Path>) -> DiscoverySettingsFile {
    let base = data_dir
        .map(Path::to_path_buf)
        .or_else(|| home.map(|h| h.join(".ltcai")));
    let Some(base_dir) = base else {
        return DiscoverySettingsFile::default();
    };
    let path = base_dir.join(DISCOVERY_SETTINGS_FILE);
    let Ok(bytes) = std::fs::read(path) else {
        return DiscoverySettingsFile::default();
    };
    serde_json::from_slice(&bytes).unwrap_or_default()
}

impl ExternalModelRootsConfig {
    pub fn from_env_lookup(lookup: impl Fn(&str) -> Option<String>) -> Self {
        let home_dir = lookup("HOME")
            .or_else(|| lookup("USERPROFILE"))
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        let opt_path = |key: &str| {
            lookup(key)
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
                .map(|v| expand_home(&v, home_dir.as_deref()))
        };
        let data_dir = opt_path(crate::paths::DATA_DIR_ENV);
        let hf_home = opt_path("HF_HOME");
        let hf_hub_cache = opt_path("HF_HUB_CACHE");
        let mut custom_dirs = Vec::new();
        if let Some(raw_dirs) = lookup(MODEL_DIRS_ENV) {
            for entry in std::env::split_paths(&raw_dirs) {
                let text = entry.to_string_lossy();
                let trimmed = text.trim();
                if !trimmed.is_empty() {
                    custom_dirs.push(expand_home(trimmed, home_dir.as_deref()));
                }
            }
        }
        let persisted = load_discovery_settings(data_dir.as_deref(), home_dir.as_deref());
        for entry in persisted.custom_dirs {
            let trimmed = entry.trim();
            if !trimmed.is_empty() {
                custom_dirs.push(expand_home(trimmed, home_dir.as_deref()));
            }
        }
        let env_downloads = lookup(ALLOW_DOWNLOADS_MODELS_ENV);
        let include_downloads =
            persisted.include_downloads || is_truthy_env(env_downloads.as_deref());
        Self {
            home_dir,
            data_dir,
            hf_home,
            hf_hub_cache,
            custom_dirs,
            include_downloads,
        }
    }

    pub fn from_env() -> Self {
        Self::from_env_lookup(|key| std::env::var(key).ok())
    }
}

pub fn resolve_read_only_model_roots(config: &ExternalModelRootsConfig) -> Vec<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(home) = config.home_dir.as_deref() {
        candidates.push(home.join(".ltcai"));
        candidates.push(home.join(".cache").join("huggingface"));
        for rel in LMSTUDIO_MODEL_REL_DIRS {
            candidates.push(home.join(rel));
        }
    }
    if let Some(path) = config.data_dir.as_ref() {
        candidates.push(path.clone());
    }
    if let Some(path) = config.hf_home.as_ref() {
        candidates.push(path.clone());
    }
    if let Some(path) = config.hf_hub_cache.as_ref() {
        candidates.push(path.clone());
    }
    if config.include_downloads {
        if let Some(home) = config.home_dir.as_deref() {
            candidates.push(home.join("Downloads"));
        }
    }
    candidates.extend(config.custom_dirs.iter().cloned());

    let mut out = Vec::new();
    for candidate in candidates {
        let expanded = expand_home(&candidate.to_string_lossy(), config.home_dir.as_deref());
        if !expanded.is_absolute() || has_parent_traversal(&expanded) {
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(&expanded) else {
            continue;
        };
        if !canonical.is_dir() || is_filesystem_root(&canonical) {
            continue;
        }
        if !out.contains(&canonical) {
            out.push(canonical);
        }
    }
    out
}

pub fn validate_external_model_path(
    raw: &Path,
    allowed_roots: &[PathBuf],
) -> Result<PathBuf, String> {
    if raw.as_os_str().is_empty() || !raw.is_absolute() {
        return Err(format!(
            "external model path {:?} must be an absolute path",
            raw
        ));
    }
    if has_parent_traversal(raw) {
        return Err(format!(
            "external model path {:?} must not contain '..' traversal segments",
            raw
        ));
    }
    let canonical = std::fs::canonicalize(raw).map_err(|err| {
        format!(
            "external model path {} cannot be resolved: {err}",
            raw.display()
        )
    })?;
    if is_filesystem_root(&canonical) {
        return Err("the filesystem root cannot be an external model path".to_string());
    }
    let mut canonical_roots = Vec::with_capacity(allowed_roots.len());
    for root in allowed_roots {
        if !root.is_absolute() || has_parent_traversal(root) {
            continue;
        }
        let Ok(resolved_root) = std::fs::canonicalize(root) else {
            continue;
        };
        if !resolved_root.is_dir() || is_filesystem_root(&resolved_root) {
            continue;
        }
        if !canonical_roots.contains(&resolved_root) {
            canonical_roots.push(resolved_root);
        }
    }
    if canonical_roots
        .iter()
        .any(|root| canonical.starts_with(root))
    {
        Ok(canonical)
    } else {
        Err(format!(
            "external model path {} is outside every allowed read-only model root",
            raw.display()
        ))
    }
}

pub fn bwrap_ro_bind_args(roots: &[PathBuf]) -> Vec<String> {
    let mut seen: Vec<PathBuf> = Vec::new();
    let mut args = Vec::new();
    for root in roots {
        if !root.is_absolute() || has_parent_traversal(root) {
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(root) else {
            continue;
        };
        if is_filesystem_root(&canonical) || seen.contains(&canonical) {
            continue;
        }
        let text = canonical.to_string_lossy().into_owned();
        args.push("--ro-bind".to_string());
        args.push(text.clone());
        args.push(text);
        seen.push(canonical);
    }
    args
}

fn quote_seatbelt(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

pub fn seatbelt_read_only_rules(roots: &[PathBuf]) -> String {
    let mut canonical_roots: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !root.is_absolute() || has_parent_traversal(root) {
            continue;
        }
        let Ok(canonical) = std::fs::canonicalize(root) else {
            continue;
        };
        if !canonical.is_dir() || is_filesystem_root(&canonical) {
            continue;
        }
        if !canonical_roots.contains(&canonical) {
            canonical_roots.push(canonical);
        }
    }
    if canonical_roots.is_empty() {
        return String::new();
    }
    let mut ancestors: Vec<PathBuf> = Vec::new();
    for root in &canonical_roots {
        for ancestor in root.ancestors().skip(1) {
            if ancestor.as_os_str().is_empty() || is_filesystem_root(ancestor) {
                continue;
            }
            let owned = ancestor.to_path_buf();
            if !ancestors.contains(&owned) {
                ancestors.push(owned);
            }
        }
    }
    let mut out = String::from("(allow file-read-metadata (literal \"/\")");
    for ancestor in &ancestors {
        out.push_str(&format!(
            " (literal {})",
            quote_seatbelt(&ancestor.to_string_lossy())
        ));
    }
    for root in &canonical_roots {
        out.push_str(&format!(
            " (subpath {})",
            quote_seatbelt(&root.to_string_lossy())
        ));
    }
    out.push_str(")\n(allow file-read*");
    for root in &canonical_roots {
        out.push_str(&format!(
            " (subpath {})",
            quote_seatbelt(&root.to_string_lossy())
        ));
    }
    out.push_str(")\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_host_parser_accepts_loopback_and_rejects_remote_hosts() {
        for ok in [
            "localhost",
            "localhost:4825",
            "127.0.0.1",
            "127.0.0.1:8080",
            "::1",
            "[::1]",
            "[::1]:4825",
            "LOCALHOST.",
        ] {
            assert!(is_loopback_host(ok), "{ok}");
        }
        for bad in [
            "",
            "example.com",
            "example.com:443",
            "127.0.0.2",
            "169.254.169.254",
            "[::1]extra",
            "localhost.evil.com",
        ] {
            assert!(!is_loopback_host(bad), "{bad}");
        }
    }

    #[test]
    fn seatbelt_command_assembles_params_profile_and_program() {
        let cmd = seatbelt_command(
            sandbox_exec_path(),
            "(version 1)\n(deny default)\n",
            &[("EXEC", "/bin/echo"), ("ROOT", "/tmp/work")],
            Path::new("/bin/echo"),
        );
        assert_eq!(cmd.get_program(), sandbox_exec_path());
        let args: Vec<String> = cmd
            .get_args()
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            args,
            vec![
                "-D",
                "EXEC=/bin/echo",
                "-D",
                "ROOT=/tmp/work",
                "-p",
                "(version 1)\n(deny default)\n",
                "/bin/echo",
            ]
        );
    }

    #[test]
    fn bwrap_base_args_never_include_share_net() {
        let with_clear = bwrap_base_args(true);
        assert!(with_clear.contains(&"--unshare-all".to_string()));
        assert!(with_clear.contains(&"--clearenv".to_string()));
        assert!(!with_clear.contains(&"--share-net".to_string()));
        let without_clear = bwrap_base_args(false);
        assert!(without_clear.contains(&"--unshare-all".to_string()));
        assert!(!without_clear.contains(&"--clearenv".to_string()));
        assert!(!without_clear.contains(&"--share-net".to_string()));
    }

    #[test]
    fn external_model_roots_include_lmstudio_and_custom_dirs_and_gate_downloads() {
        let dir = tempfile::tempdir().expect("dir");
        let home = dir.path().join("home");
        let ltcai = home.join(".ltcai");
        let lmstudio_a = home.join(".lmstudio").join("models");
        let lmstudio_b = home.join(".cache").join("lm-studio").join("models");
        let downloads = home.join("Downloads");
        let custom_env = dir.path().join("custom_env");
        let custom_file = dir.path().join("custom_file");
        let outside = dir.path().join("outside");
        for path in [
            &ltcai,
            &lmstudio_a,
            &lmstudio_b,
            &downloads,
            &custom_env,
            &custom_file,
            &outside,
        ] {
            std::fs::create_dir_all(path).expect("mkdir");
        }
        std::fs::write(
            ltcai.join(DISCOVERY_SETTINGS_FILE),
            serde_json::json!({
                "custom_dirs": [custom_file, "/", "relative/path"],
                "include_downloads": false
            })
            .to_string(),
        )
        .expect("write settings");

        let env_model_dirs =
            std::env::join_paths([&custom_env, &PathBuf::from("/"), &PathBuf::from("rel")])
                .expect("join")
                .to_string_lossy()
                .into_owned();
        let cfg = ExternalModelRootsConfig::from_env_lookup(|key| match key {
            "HOME" => Some(home.to_string_lossy().into_owned()),
            MODEL_DIRS_ENV => Some(env_model_dirs.clone()),
            _ => None,
        });
        let roots = resolve_read_only_model_roots(&cfg);
        assert!(roots.contains(&lmstudio_a.canonicalize().expect("canon")));
        assert!(roots.contains(&lmstudio_b.canonicalize().expect("canon")));
        assert!(roots.contains(&custom_env.canonicalize().expect("canon")));
        assert!(roots.contains(&custom_file.canonicalize().expect("canon")));
        assert!(!roots.contains(&downloads.canonicalize().expect("canon")));
        assert!(!roots.contains(&PathBuf::from("/")));

        assert!(validate_external_model_path(&lmstudio_a, &roots).is_ok());
        assert!(validate_external_model_path(&custom_env, &roots).is_ok());
        assert!(validate_external_model_path(&custom_file, &roots).is_ok());
        assert!(validate_external_model_path(&downloads, &roots).is_err());
        assert!(validate_external_model_path(&outside, &roots).is_err());
        assert!(
            validate_external_model_path(&custom_env.join("..").join("outside"), &roots).is_err()
        );

        #[cfg(unix)]
        {
            let escape_link = lmstudio_a.join("escape");
            std::os::unix::fs::symlink(&outside, &escape_link).expect("symlink");
            assert!(validate_external_model_path(&escape_link, &roots).is_err());
        }

        let opted_in_env = ExternalModelRootsConfig::from_env_lookup(|key| match key {
            "HOME" => Some(home.to_string_lossy().into_owned()),
            ALLOW_DOWNLOADS_MODELS_ENV => Some("1".to_string()),
            _ => None,
        });
        let roots_with_dl = resolve_read_only_model_roots(&opted_in_env);
        assert!(validate_external_model_path(&downloads, &roots_with_dl).is_ok());

        std::fs::write(
            ltcai.join(DISCOVERY_SETTINGS_FILE),
            serde_json::json!({
                "custom_dirs": [],
                "include_downloads": true
            })
            .to_string(),
        )
        .expect("write settings");
        let opted_in_file = ExternalModelRootsConfig::from_env_lookup(|key| match key {
            "HOME" => Some(home.to_string_lossy().into_owned()),
            _ => None,
        });
        let roots_with_file_dl = resolve_read_only_model_roots(&opted_in_file);
        assert!(validate_external_model_path(&downloads, &roots_with_file_dl).is_ok());
    }

    #[test]
    fn bwrap_and_seatbelt_helpers_emit_read_only_rules_only() {
        let dir = tempfile::tempdir().expect("dir");
        let models = dir.path().join("models");
        std::fs::create_dir_all(&models).expect("mkdir");
        let canon = models.canonicalize().expect("canon");
        let fs_root = dir
            .path()
            .ancestors()
            .last()
            .expect("filesystem root")
            .to_path_buf();

        let bwrap = bwrap_ro_bind_args(&[models.clone(), fs_root.clone()]);
        assert_eq!(
            bwrap,
            vec![
                "--ro-bind".to_string(),
                canon.to_string_lossy().into_owned(),
                canon.to_string_lossy().into_owned(),
            ]
        );
        assert!(!bwrap.contains(&"--bind".to_string()));

        let sb = seatbelt_read_only_rules(&[models, fs_root]);
        let quoted = quote_seatbelt(&canon.to_string_lossy());
        assert!(sb.contains("(allow file-read*"));
        assert!(sb.contains("(allow file-read-metadata"));
        assert!(sb.contains(&format!("(subpath {quoted})")));
        assert!(!sb.contains("file-write"));
        assert!(!sb.contains("process-exec"));
    }
}
