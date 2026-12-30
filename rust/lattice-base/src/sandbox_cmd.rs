use std::path::Path;
use std::process::Command;

const LOOPBACK_HOSTS: &[&str] = &["localhost", "127.0.0.1", "::1"];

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
}
