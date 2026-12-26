//! Sockets and addresses of another process.

use std::fs::{self, File};
use std::io::{self, ErrorKind};
use std::mem::{size_of, size_of_val};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::os::fd::{AsRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use super::{done, owned};

/// Names a single thread instead of its whole process. Kernels before 6.9 refuse it.
const ONE_THREAD: libc::c_uint = libc::O_EXCL as libc::c_uint;
/// The longest address of any family.
const LONGEST: usize = size_of::<libc::sockaddr_storage>();
const PATH_AT: usize = 2;
const LISTENS: u8 = 10;

fn wrong(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

/// An address that a program gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Address {
    /// Ends a connection.
    Nowhere,
    Internet(SocketAddr),
    /// The name of a unix socket without a file, from its leading zero on.
    Named(Vec<u8>),
    Path(PathBuf),
    Other,
}

impl Address {
    pub(super) fn parse(bytes: &[u8]) -> io::Result<Self> {
        let family = bytes.first_chunk().ok_or_else(|| wrong(libc::EINVAL))?;
        let port = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
        match i32::from(u16::from_ne_bytes(*family)) {
            libc::AF_UNSPEC => Ok(Self::Nowhere),
            libc::AF_INET if bytes.len() >= 16 => {
                let ip: [u8; 4] = bytes[4..8].try_into().map_err(io::Error::other)?;
                let address = SocketAddrV4::new(Ipv4Addr::from(ip), port(2));
                Ok(Self::Internet(address.into()))
            }
            libc::AF_INET6 if bytes.len() >= 24 => {
                let ip: [u8; 16] = bytes[8..24].try_into().map_err(io::Error::other)?;
                let address = SocketAddrV6::new(Ipv6Addr::from(ip), port(2), 0, 0);
                Ok(Self::Internet(address.into()))
            }
            libc::AF_UNIX => match &bytes[PATH_AT..] {
                [] => Err(wrong(libc::EINVAL)),
                name @ [0, ..] => Ok(Self::Named(name.to_vec())),
                path => {
                    let end = path.iter().position(|byte| *byte == 0);
                    let path = path[..end.unwrap_or(path.len())].to_vec();
                    Ok(Self::Path(std::ffi::OsString::from_vec(path).into()))
                }
            },
            libc::AF_INET | libc::AF_INET6 => Err(wrong(libc::EINVAL)),
            _ => Ok(Self::Other),
        }
    }

    fn bytes(&self) -> io::Result<Vec<u8>> {
        let start = |family: i32| (family as u16).to_ne_bytes().to_vec();
        let mut bytes;
        match self {
            Self::Nowhere => {
                bytes = start(libc::AF_UNSPEC);
                bytes.resize(16, 0);
            }
            Self::Internet(SocketAddr::V4(address)) => {
                bytes = start(libc::AF_INET);
                bytes.extend(address.port().to_be_bytes());
                bytes.extend(address.ip().octets());
                bytes.resize(16, 0);
            }
            Self::Internet(SocketAddr::V6(address)) => {
                bytes = start(libc::AF_INET6);
                bytes.extend(address.port().to_be_bytes());
                bytes.extend([0; 4]);
                bytes.extend(address.ip().octets());
                bytes.extend([0; 4]);
            }
            Self::Named(name) => {
                bytes = start(libc::AF_UNIX);
                bytes.extend(name);
            }
            Self::Path(path) => {
                bytes = start(libc::AF_UNIX);
                bytes.extend(path.as_os_str().as_encoded_bytes());
                bytes.push(0);
            }
            Self::Other => return Err(wrong(libc::EAFNOSUPPORT)),
        }
        Ok(bytes)
    }
}

/// A socket that belongs to a program and to this process at the same time.
pub(super) struct Socket(OwnedFd);

impl Socket {
    pub(super) fn family(&self) -> io::Result<i32> {
        let mut family = 0i32;
        let mut size = size_of::<i32>() as libc::socklen_t;
        // SAFETY: the kernel writes at most `size` bytes to `family`.
        let told = unsafe {
            libc::getsockopt(
                self.0.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_DOMAIN,
                (&raw mut family).cast(),
                &mut size,
            )
        };
        done(told.into())?;
        Ok(family)
    }

    fn name(&self) -> io::Result<Address> {
        let mut bytes = [0u8; LONGEST];
        let mut size = LONGEST as libc::socklen_t;
        // SAFETY: the kernel writes at most `size` bytes to `bytes`.
        let told =
            unsafe { libc::getsockname(self.0.as_raw_fd(), bytes.as_mut_ptr().cast(), &mut size) };
        done(told.into())?;
        Address::parse(&bytes[..(size as usize).min(LONGEST)])
    }

    /// The internet address that the socket is bound to.
    pub(super) fn local(&self) -> io::Result<Option<SocketAddr>> {
        Ok(match self.name()? {
            // WHY: every address of this machine is not the loopback one.
            Address::Internet(address) if !address.ip().to_canonical().is_unspecified() => {
                Some(address)
            }
            _ => None,
        })
    }

    pub(super) fn listen(&self, backlog: i32) -> io::Result<()> {
        // SAFETY: the call takes a descriptor that this value owns.
        done(unsafe { libc::listen(self.0.as_raw_fd(), backlog) }.into()).map(|_| ())
    }

    pub(super) fn connect(&self, address: &Address) -> io::Result<()> {
        let bytes = address.bytes()?;
        // SAFETY: the kernel reads as many bytes as `bytes` holds.
        let answer = unsafe {
            libc::connect(
                self.0.as_raw_fd(),
                bytes.as_ptr().cast(),
                bytes.len() as libc::socklen_t,
            )
        };
        done(answer.into()).map(|_| ())
    }

    /// Whether a call on it can wait for the other end.
    pub(super) fn waits(&self) -> bool {
        // SAFETY: the call takes a descriptor that this value owns.
        let flags = unsafe { libc::fcntl(self.0.as_raw_fd(), libc::F_GETFL) };
        flags & libc::O_NONBLOCK == 0
    }

    fn number(&self) -> io::Result<u32> {
        let copy = File::from(self.0.try_clone()?);
        Ok(copy.metadata()?.ino() as u32)
    }
}

/// How others of the same tree name a unix socket.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum LocalName {
    File { device: u64, inode: u64 },
    Abstract(Vec<u8>),
}

/// A unix socket that a program of the tree made and listens on.
pub(super) struct Listening {
    number: u32,
    cookie: [u32; 2],
    /// Keeps the inode from being given to a socket of someone else.
    file: Option<OwnedFd>,
}

impl Listening {
    /// Whether the socket is still there and listens, and so still has its name.
    pub(super) fn lives(&self) -> bool {
        look_up(self.number, self.cookie).is_ok_and(|seen| seen.listens)
    }

    /// The address of the very file that was checked, for sockets that have one.
    pub(super) fn path(&self) -> Option<Address> {
        self.file.as_ref().map(address_of)
    }
}

fn address_of(file: &OwnedFd) -> Address {
    Address::Path(format!("/proc/self/fd/{}", file.as_raw_fd()).into())
}

fn name_of(file: &OwnedFd) -> io::Result<LocalName> {
    let known = fs::metadata(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    if !known.file_type().is_socket() {
        return Err(wrong(libc::ECONNREFUSED));
    }
    Ok(LocalName::File {
        device: known.dev(),
        inode: known.ino(),
    })
}

/// The process behind a call that waits.
pub(super) struct Theirs {
    thread: u32,
    handle: OwnedFd,
}

impl Theirs {
    pub(super) fn open(thread: u32) -> io::Result<Self> {
        if thread == 0 {
            return Err(wrong(libc::ESRCH));
        }
        let handle = match open_process(thread, ONE_THREAD) {
            Err(error) if error.raw_os_error() == Some(libc::EINVAL) => {
                open_process(leader(thread)?, 0)?
            }
            other => other?,
        };
        Ok(Self { thread, handle })
    }

    pub(super) fn socket(&self, number: RawFd) -> io::Result<Socket> {
        borrow(&self.handle, number).map(Socket)
    }

    /// Reads an address from the memory of the process. It is read once and never again.
    pub(super) fn address(&self, at: u64, size: u32) -> io::Result<Address> {
        let size = size as usize;
        if size > LONGEST {
            return Err(wrong(libc::EINVAL));
        }
        let mut bytes = [0u8; LONGEST];
        read_memory(self.thread, at, &mut bytes[..size])?;
        Address::parse(&bytes[..size])
    }

    /// Opens a path as the process sees it, without using the file.
    pub(super) fn open_path(&self, path: &Path) -> io::Result<OwnedFd> {
        let base = PathBuf::from(format!("/proc/{}", self.thread));
        let seen = match path.strip_prefix("/") {
            Ok(rest) => base.join("root").join(rest),
            Err(_) => base.join("cwd").join(path),
        };
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH)
            .open(seen)?;
        Ok(file.into())
    }

    /// Finds out under which name others can reach a socket that listens.
    ///
    /// The path that a socket was bound to may lead to the socket of someone else by now, so
    /// the kernel is asked which file belongs to this one.
    pub(super) fn listening(&self, socket: &Socket) -> io::Result<Option<(LocalName, Listening)>> {
        let number = socket.number()?;
        let seen = look_up(number, [u32::MAX; 2])?;
        let mut found = Listening {
            number,
            cookie: seen.cookie,
            file: None,
        };
        match socket.name()? {
            Address::Named(name) => Ok(Some((LocalName::Abstract(name), found))),
            Address::Path(path) => {
                let file = self.open_path(&path)?;
                let name = name_of(&file)?;
                let LocalName::File { inode, .. } = name else {
                    return Ok(None);
                };
                if seen.file != Some((inode as u32, self.device(&file)?)) {
                    return Ok(None);
                }
                found.file = Some(file);
                Ok(Some((name, found)))
            }
            _ => Ok(None),
        }
    }

    /// The device of a file as the kernel numbers it, which `stat` may tell differently.
    fn device(&self, file: &OwnedFd) -> io::Result<u32> {
        let missing = || io::Error::from(ErrorKind::NotFound);
        let about = fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
        let mount = about
            .lines()
            .find_map(|line| line.strip_prefix("mnt_id:"))
            .ok_or_else(missing)?;
        let mounts = fs::read_to_string(format!("/proc/{}/mountinfo", self.thread))?;
        let (major, minor) = mounts
            .lines()
            .map(|line| line.split(' '))
            .find_map(|mut parts| {
                (parts.next() == Some(mount.trim())).then(|| parts.nth(1)?.split_once(':'))?
            })
            .ok_or_else(missing)?;
        let number = |text: &str| text.parse::<u32>().map_err(io::Error::other);
        Ok(number(major)? << 20 | number(minor)?)
    }

    pub(super) fn target(&self, path: &Path) -> io::Result<LocalName> {
        name_of(&self.open_path(path)?)
    }
}

fn open_process(process: u32, flags: libc::c_uint) -> io::Result<OwnedFd> {
    // SAFETY: the call takes plain numbers.
    owned(unsafe { libc::syscall(libc::SYS_pidfd_open, process, flags) })
}

fn borrow(process: &OwnedFd, number: RawFd) -> io::Result<OwnedFd> {
    // SAFETY: the call takes a descriptor that lives and plain numbers.
    owned(unsafe { libc::syscall(libc::SYS_pidfd_getfd, process.as_raw_fd(), number, 0) })
}

fn leader(thread: u32) -> io::Result<u32> {
    let status = fs::read_to_string(format!("/proc/{thread}/status"))?;
    status
        .lines()
        .find_map(|line| line.strip_prefix("Tgid:")?.trim().parse().ok())
        .ok_or_else(|| wrong(libc::ESRCH))
}

fn read_memory(process: u32, at: u64, bytes: &mut [u8]) -> io::Result<()> {
    let here = libc::iovec {
        iov_base: bytes.as_mut_ptr().cast(),
        iov_len: bytes.len(),
    };
    let there = libc::iovec {
        iov_base: at as usize as *mut libc::c_void,
        iov_len: bytes.len(),
    };
    // SAFETY: `here` covers `bytes`, and the kernel checks the other range by itself.
    let read = unsafe { libc::process_vm_readv(process as libc::pid_t, &here, 1, &there, 1, 0) };
    if done(read as libc::c_long)? as usize == bytes.len() {
        Ok(())
    } else {
        Err(wrong(libc::EFAULT))
    }
}

/// Whether this process can take a socket and read an address of its children.
pub(super) fn can_borrow() -> bool {
    let scope = fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope")
        .ok()
        .and_then(|text| text.trim().parse::<u32>().ok())
        .unwrap_or(0);
    // SAFETY: the call takes nothing and cannot fail.
    let root = unsafe { libc::geteuid() } == 0;
    if scope > 2 || (scope == 2 && !root) {
        return false;
    }
    let own = std::process::id();
    let given = [7u8];
    let mut read = [0u8];
    open_process(own, 0).is_ok_and(|handle| borrow(&handle, handle.as_raw_fd()).is_ok())
        && read_memory(own, given.as_ptr() as u64, &mut read).is_ok()
        && read == given
}

/// What the kernel tells about a unix socket.
struct Seen {
    listens: bool,
    cookie: [u32; 2],
    /// The inode, of which only the lower half is told, and the device.
    file: Option<(u32, u32)>,
}

/// Asks the kernel about the unix socket with this inode.
fn look_up(number: u32, cookie: [u32; 2]) -> io::Result<Seen> {
    const BY_FAMILY: u32 = 20;
    const REQUEST: u32 = 1;
    const FILE: u32 = 2;
    const HEAD: usize = 16;
    const ABOUT: usize = 16;
    let kind = libc::SOCK_RAW | libc::SOCK_CLOEXEC;
    // SAFETY: the call takes plain numbers.
    let kernel =
        owned(unsafe { libc::socket(libc::AF_NETLINK, kind, libc::NETLINK_SOCK_DIAG) }.into())?;
    let ask: [u32; 10] = [
        size_of::<[u32; 10]>() as u32,
        BY_FAMILY | REQUEST << 16,
        1,
        0,
        libc::AF_UNIX as u32,
        u32::MAX,
        number,
        FILE,
        cookie[0],
        cookie[1],
    ];
    // SAFETY: the kernel reads as many bytes as `ask` holds.
    done(unsafe {
        libc::send(
            kernel.as_raw_fd(),
            ask.as_ptr().cast(),
            size_of_val(&ask),
            0,
        )
    } as libc::c_long)?;
    let mut words = [0u32; 256];
    // SAFETY: the kernel writes at most as many bytes as `words` holds.
    let got = done(unsafe {
        libc::recv(
            kernel.as_raw_fd(),
            words.as_mut_ptr().cast(),
            size_of_val(&words),
            0,
        )
    } as libc::c_long)? as usize;
    let answer: Vec<u8> = words.iter().flat_map(|word| word.to_ne_bytes()).collect();
    let answer = &answer[..got.min(answer.len())];
    if answer.len() < HEAD + ABOUT || words[1] & 0xffff != BY_FAMILY {
        return Err(ErrorKind::NotFound.into());
    }
    let mut file = None;
    let mut rest = &answer[HEAD + ABOUT..];
    while let [a, b, c, d, ..] = *rest {
        let size = usize::from(u16::from_ne_bytes([a, b]));
        let named = u16::from_ne_bytes([c, d]);
        let value = |at: usize| {
            rest.get(at..at + 4)?
                .try_into()
                .ok()
                .map(u32::from_ne_bytes)
        };
        if named == 1 {
            file = value(4).zip(value(8));
        }
        rest = rest.get(size.next_multiple_of(4).max(4)..).unwrap_or(&[]);
    }
    Ok(Seen {
        listens: answer[HEAD + 2] == LISTENS,
        cookie: [words[6], words[7]],
        file,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    #[test]
    fn addresses_come_back_as_they_were_given() {
        for address in [
            Address::Nowhere,
            Address::Internet("127.0.0.1:80".parse().expect("v4")),
            Address::Internet("[::1]:443".parse().expect("v6")),
            Address::Named(b"\0one\0two".to_vec()),
            Address::Path("/tmp/a b".into()),
        ] {
            let bytes = address.bytes().expect("bytes");
            assert_eq!(Address::parse(&bytes).expect("address"), address);
        }
        for bytes in [&[][..], &[1], &[1, 0], &[2, 0, 0, 80, 127, 0, 0, 1]] {
            assert!(Address::parse(bytes).is_err(), "{bytes:?}");
        }
        assert_eq!(Address::parse(&[40, 0]).expect("vsock"), Address::Other);
    }

    #[test]
    fn the_kernel_tells_which_file_belongs_to_a_socket() {
        let folder = tempfile::tempdir().expect("folder");
        let (first, second) = (folder.path().join("a"), folder.path().join("b"));
        let own = UnixListener::bind(&first).expect("bind");
        let other = UnixListener::bind(&second).expect("bind");
        let me = Theirs::open(std::process::id()).expect("process");
        let socket = me.socket(own.as_raw_fd()).expect("socket");
        let (name, listening) = me.listening(&socket).expect("asked").expect("a name");
        assert_eq!(name, me.target(&first).expect("file"));
        assert!(listening.lives());
        drop((own, socket));
        assert!(!listening.lives());

        let socket = me.socket(other.as_raw_fd()).expect("socket");
        fs::remove_file(&second).expect("remove");
        std::os::unix::fs::symlink(&first, &second).expect("link");
        assert!(me.listening(&socket).expect("asked").is_none());
    }
}
