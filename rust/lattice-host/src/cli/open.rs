use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use lattice_host::gateway::discovery::{self, HostDiscovery};

pub const USAGE: &str = "USAGE:\n    ltcai open [--print]\n\n\
Opens this machine's Lattice host in the default browser with its access link.\n\
--print writes the link to stdout instead (keep it private: it carries the install token).";

fn redirect_page(url: &str) -> String {
    let escaped = url
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;");
    format!(
        "<!doctype html><html><head><meta charset=\"utf-8\">\
         <meta name=\"referrer\" content=\"no-referrer\">\
         <meta http-equiv=\"refresh\" content=\"0;url={escaped}\"></head>\
         <body>Opening Lattice AI…</body></html>"
    )
}

pub const HAND_OFF_FILE: &str = "open.html";

pub fn write_redirect(dir: &Path, url: &str) -> std::io::Result<PathBuf> {
    lattice_auth::atomic::ensure_private_dir(dir);
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    file.write_all(redirect_page(url).as_bytes())?;
    file.as_file().sync_all()?;
    let path = dir.join(HAND_OFF_FILE);
    file.persist(&path).map_err(|err| err.error)?;
    Ok(path)
}

fn launcher(target: &Path) -> Command {
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("/usr/bin/open");
        command.arg(target);
        command
    }
    #[cfg(windows)]
    {
        let mut command = Command::new("explorer.exe");
        command.arg(target);
        command
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let mut command = Command::new("xdg-open");
        command.arg(target);
        command
    }
}

pub fn resolve() -> Result<HostDiscovery, String> {
    let path = discovery::discovery_path()
        .ok_or_else(|| "no home directory to find ~/.ltcai/host.json".to_string())?;
    discovery::read(&path).ok_or_else(|| {
        format!(
            "no running Lattice host is published at {}; start one with `ltcai serve` \
             or the desktop app",
            path.display()
        )
    })
}

pub fn entry(args: Vec<String>) -> ExitCode {
    if args
        .iter()
        .any(|arg| matches!(arg.as_str(), "-h" | "--help"))
    {
        println!("{USAGE}");
        return ExitCode::SUCCESS;
    }
    if let Some(unknown) = args.iter().find(|arg| arg.as_str() != "--print") {
        eprintln!("lattice-host: unknown option {unknown}\n\n{USAGE}");
        return ExitCode::from(2);
    }
    let record = match resolve() {
        Ok(record) => record,
        Err(message) => {
            eprintln!("lattice-host: {message}");
            return ExitCode::from(3);
        }
    };
    let url = record.app_url();
    if args.iter().any(|arg| arg == "--print") {
        println!("{url}");
        return ExitCode::SUCCESS;
    }
    let dir = discovery::discovery_path()
        .and_then(|path| path.parent().map(Path::to_path_buf))
        .unwrap_or_else(std::env::temp_dir);
    let page = match write_redirect(&dir, &url) {
        Ok(page) => page,
        Err(error) => {
            eprintln!("lattice-host: cannot prepare the browser hand-off: {error}");
            return ExitCode::FAILURE;
        }
    };
    let launched = launcher(&page)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    match launched {
        Ok(status) if status.success() => {
            println!("Opened {} in the default browser.", record.origin);
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!(
                "lattice-host: no browser could be launched; run `ltcai open --print` and \
                 paste the link into a browser on this machine"
            );
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_hand_off_page_redirects_privately_and_escapes_the_url() {
        let dir = tempfile::tempdir().unwrap();
        let path =
            write_redirect(dir.path(), "http://127.0.0.1:4825/app?lattice_token=a&b\"<").unwrap();
        assert_eq!(path, dir.path().join(HAND_OFF_FILE));
        let body = std::fs::read_to_string(&path).unwrap();
        write_redirect(dir.path(), "http://127.0.0.1:1/app").unwrap();
        assert!(std::fs::read_to_string(&path)
            .unwrap()
            .contains("127.0.0.1:1"));
        assert!(body.contains("url=http://127.0.0.1:4825/app?lattice_token=a&amp;b&quot;&lt;"));
        assert!(body.contains("no-referrer"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
    }

    #[test]
    fn the_usage_names_the_print_flag() {
        assert!(USAGE.contains("--print"));
    }
}
