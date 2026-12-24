//! Which programs this process may drive, and which ones host a terminal.

use lattice_control_core::sink::{classify_host, HostClass, ProcessTty};

/// Why a window is never driven.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Barrier {
    /// The control process itself has more rights than it should.
    OwnRights,
    /// The window belongs to a program of another user, such as root.
    Foreign,
    /// Linux did not say what the window belongs to.
    Unknown,
}

impl Barrier {
    pub fn reason(self) -> &'static str {
        match self {
            Self::OwnRights => "desktop control runs as root; start the application as yourself",
            Self::Foreign => {
                "the window belongs to a program of another user, which is never controlled"
            }
            Self::Unknown => "Linux does not tell who runs the program of this window",
        }
    }
}

/// Whether a process of user `own` may drive one of user `target`.
pub fn may_drive(own: u32, target: Option<u32>) -> Result<(), Barrier> {
    match target {
        _ if own == 0 => Err(Barrier::OwnRights),
        None => Err(Barrier::Unknown),
        Some(target) if target != own => Err(Barrier::Foreign),
        Some(_) => Ok(()),
    }
}

const TERMINALS: [&str; 26] = [
    "alacritty",
    "blackbox-terminal",
    "cool-retro-term",
    "deepin-terminal",
    "foot",
    "footclient",
    "ghostty",
    "gnome-terminal-server",
    "guake",
    "kgx",
    "kitty",
    "konsole",
    "lxterminal",
    "mate-terminal",
    "mlterm",
    "ptyxis",
    "qterminal",
    "rio",
    "st",
    "terminator",
    "terminology",
    "tilix",
    "urxvt",
    "wezterm-gui",
    "xfce4-terminal",
    "xterm",
];

const REMOTE_SCREENS: [&str; 18] = [
    "anydesk",
    "gnome-boxes",
    "gnome-connections",
    "krdc",
    "moonlight",
    "parsecd",
    "qemu-system-x86_64",
    "remmina",
    "remote-viewer",
    "rustdesk",
    "ssh",
    "teamviewer",
    "virt-manager",
    "virt-viewer",
    "virtualboxvm",
    "vmware-vmx",
    "vncviewer",
    "xfreerdp",
];

/// What `root` hosts. `program` is the name of its program file.
///
/// A terminal gives the shell inside a pseudo-terminal of its own, which the
/// process table shows. The names cover terminals whose shell runs elsewhere,
/// such as the ones a shared server or a container starts.
pub fn host_of(root: u32, program: &str, table: &[ProcessTty]) -> HostClass {
    if !table.iter().any(|process| process.pid == root) {
        return HostClass::Unknown;
    }
    let program = program.to_ascii_lowercase();
    let last = program.rsplit(['.', ':']).next().unwrap_or(&program);
    let is = |known: &[&str]| {
        known.contains(&program.as_str())
            || known.contains(&last)
            || known
                .iter()
                .any(|name| name.len() > 3 && program.starts_with(&format!("{name}-")))
    };
    if is(&REMOTE_SCREENS) {
        return HostClass::OpaqueRemote;
    }
    if is(&TERMINALS) {
        return HostClass::HostsPty;
    }
    classify_host(root, table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn root_and_other_users_are_refused() {
        assert_eq!(may_drive(1000, Some(1000)), Ok(()));
        assert_eq!(may_drive(1000, Some(0)), Err(Barrier::Foreign));
        assert_eq!(may_drive(1000, Some(1001)), Err(Barrier::Foreign));
        assert_eq!(may_drive(1000, None), Err(Barrier::Unknown));
        for target in [Some(0), Some(1000), None] {
            assert_eq!(may_drive(0, target), Err(Barrier::OwnRights));
        }
    }

    #[test]
    fn terminals_editors_with_a_shell_and_remote_screens_are_told_apart() {
        let row = |pid, parent, tty| ProcessTty { pid, parent, tty };
        let table = [
            row(10, 1, Some(7)),
            row(11, 10, Some(7)),
            row(20, 1, None),
            row(21, 20, None),
            row(22, 21, Some(9)),
            row(30, 1, None),
        ];
        assert_eq!(host_of(10, "gedit", &table), HostClass::Ordinary);
        assert_eq!(host_of(20, "code", &table), HostClass::HostsPty);
        assert_eq!(host_of(99, "gedit", &table), HostClass::Unknown);
        for (name, class) in [
            ("xterm", HostClass::HostsPty),
            ("org.gnome.Ptyxis", HostClass::HostsPty),
            ("org.kde.konsole", HostClass::HostsPty),
            ("python3:guake", HostClass::HostsPty),
            ("VirtualBoxVM", HostClass::OpaqueRemote),
            ("xfreerdp-x11", HostClass::OpaqueRemote),
            ("standardnotes", HostClass::Ordinary),
        ] {
            assert_eq!(host_of(30, name, &table), class, "{name}");
        }
    }
}
