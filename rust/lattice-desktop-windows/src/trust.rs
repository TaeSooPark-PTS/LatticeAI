//! Which windows this process may drive, and which ones host a terminal.

use lattice_control_core::sink::{classify_host, HostClass, ProcessTty};

/// Integrity of an ordinary program.
pub const MEDIUM: u32 = 0x2000;
/// Integrity of a program that runs as administrator.
pub const HIGH: u32 = 0x3000;

/// Why a window is never driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Barrier {
    /// The control process itself has more rights than it should.
    OwnRights,
    /// The window belongs to an administrator program or a system service.
    Elevated,
    /// Windows did not say what the window belongs to.
    Unknown,
}

impl Barrier {
    pub fn reason(self) -> &'static str {
        match self {
            Self::OwnRights => {
                "desktop control runs as administrator; start the application without administrator rights"
            }
            Self::Elevated => {
                "the window belongs to a program that runs as administrator, which is never controlled"
            }
            Self::Unknown => "Windows does not tell which rights the program of this window has",
        }
    }
}

/// Whether a process of integrity `own` may drive one of integrity `target`.
///
/// Windows drops input to a stronger program without an error, so the check
/// has to come first.
pub fn may_drive(own: Option<u32>, target: Option<u32>) -> Result<(), Barrier> {
    match (own, target) {
        (Some(own), _) if own >= HIGH => Err(Barrier::OwnRights),
        (None, _) | (_, None) => Err(Barrier::Unknown),
        (_, Some(target)) if target >= HIGH => Err(Barrier::Elevated),
        (Some(own), Some(target)) if target > own => Err(Barrier::Elevated),
        _ => Ok(()),
    }
}

const CONSOLE_HOSTS: [&str; 2] = ["conhost.exe", "openconsole.exe"];

const TERMINALS: [&str; 16] = [
    "windowsterminal.exe",
    "wt.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "powershell_ise.exe",
    "bash.exe",
    "wsl.exe",
    "wslhost.exe",
    "mintty.exe",
    "alacritty.exe",
    "wezterm-gui.exe",
    "conemu64.exe",
    "putty.exe",
    "kitty.exe",
    "hyper.exe",
];

const REMOTE_SCREENS: [&str; 16] = [
    "mstsc.exe",
    "msrdc.exe",
    "msrdcw.exe",
    "windows365.exe",
    "teamviewer.exe",
    "anydesk.exe",
    "rustdesk.exe",
    "parsecd.exe",
    "vncviewer.exe",
    "vmware.exe",
    "vmplayer.exe",
    "vmware-view.exe",
    "virtualboxvm.exe",
    "vmconnect.exe",
    "wfica32.exe",
    "cdviewer.exe",
];

/// One running process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Running {
    pub pid: u32,
    pub parent: u32,
    /// Name of the program file.
    pub program: String,
}

/// What `root` hosts. A console window has its host as a child process, both
/// in a terminal and in an editor with a terminal inside.
pub fn host_of(root: u32, running: &[Running]) -> HostClass {
    let Some(own) = running.iter().find(|process| process.pid == root) else {
        return HostClass::Unknown;
    };
    let is = |known: &[&str], program: &str| known.iter().any(|k| k.eq_ignore_ascii_case(program));
    if is(&REMOTE_SCREENS, &own.program) {
        return HostClass::OpaqueRemote;
    }
    if is(&CONSOLE_HOSTS, &own.program) || is(&TERMINALS, &own.program) {
        return HostClass::HostsPty;
    }
    let table: Vec<ProcessTty> = running
        .iter()
        .map(|process| ProcessTty {
            pid: process.pid,
            parent: process.parent,
            tty: is(&CONSOLE_HOSTS, &process.program).then_some(u64::from(process.pid)),
        })
        .collect();
    classify_host(root, &table)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(pid: u32, parent: u32, program: &str) -> Running {
        Running {
            pid,
            parent,
            program: program.into(),
        }
    }

    #[test]
    fn administrator_windows_and_unknown_rights_are_refused() {
        assert_eq!(may_drive(Some(MEDIUM), Some(MEDIUM)), Ok(()));
        assert_eq!(may_drive(Some(MEDIUM), Some(0x1000)), Ok(()));
        for target in [HIGH, 0x4000, 0x2100] {
            assert_eq!(
                may_drive(Some(MEDIUM), Some(target)),
                Err(Barrier::Elevated)
            );
        }
        assert_eq!(may_drive(Some(MEDIUM), None), Err(Barrier::Unknown));
        assert_eq!(may_drive(None, Some(MEDIUM)), Err(Barrier::Unknown));
    }

    #[test]
    fn a_control_process_with_administrator_rights_drives_nothing() {
        for target in [Some(MEDIUM), Some(HIGH), None] {
            assert_eq!(may_drive(Some(HIGH), target), Err(Barrier::OwnRights));
        }
    }

    #[test]
    fn terminals_editors_with_a_shell_and_remote_screens_are_told_apart() {
        let running = [
            row(10, 1, "notepad.exe"),
            row(20, 1, "Code.exe"),
            row(21, 20, "Code.exe"),
            row(22, 21, "pwsh.exe"),
            row(23, 21, "OpenConsole.exe"),
            row(30, 1, "WindowsTerminal.exe"),
            row(40, 1, "MSTSC.EXE"),
            row(50, 1, "conhost.exe"),
        ];
        assert_eq!(host_of(10, &running), HostClass::Ordinary);
        assert_eq!(host_of(20, &running), HostClass::HostsPty);
        assert_eq!(host_of(30, &running), HostClass::HostsPty);
        assert_eq!(host_of(40, &running), HostClass::OpaqueRemote);
        assert_eq!(host_of(50, &running), HostClass::HostsPty);
        assert_eq!(host_of(99, &running), HostClass::Unknown);
    }
}
