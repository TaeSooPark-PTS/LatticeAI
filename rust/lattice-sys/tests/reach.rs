//! A program that tries to get out, and one that works with others on this machine.
#![cfg(all(
    target_os = "linux",
    any(target_arch = "x86_64", target_arch = "aarch64")
))]

use std::ffi::CString;
use std::io::{self, ErrorKind, Read, Write};
use std::mem::{size_of_val, zeroed};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::linux::net::SocketAddrExt;
use std::os::unix::net::{SocketAddr as LocalAddr, UnixDatagram, UnixListener, UnixStream};
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use lattice_sys::reach::{hold, is_held, Reach};

const INSIDE: &str = "LATTICE_TEST_HELD";
const OUTER: &str = "LATTICE_TEST_OUTER";
const RACES: Duration = Duration::from_secs(2);
const LIMIT: Duration = Duration::from_secs(1);

/// One test at a time, since they look at the threads of this process.
fn alone() -> MutexGuard<'static, ()> {
    static TURN: Mutex<()> = Mutex::new(());
    TURN.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Programs outside the tree, and how often they were reached.
struct Outside {
    address: SocketAddr,
    folder: tempfile::TempDir,
    contacts: Arc<AtomicUsize>,
}

/// An address of this machine that is not the loopback one. Nothing is sent to find it.
fn outer_address() -> IpAddr {
    let probe = UdpSocket::bind("0.0.0.0:0").expect("socket");
    probe.connect("192.0.2.1:9").expect("a route");
    let found = probe.local_addr().expect("address").ip();
    assert!(found.is_ipv4() && !found.is_loopback(), "{found}");
    found
}

impl Outside {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("folder");
        let streams = TcpListener::bind((outer_address(), 0)).expect("bind");
        let address = streams.local_addr().expect("address");
        let packets = UdpSocket::bind(address).expect("bind");
        let path = |name: &str| folder.path().join(name);
        let local = UnixListener::bind(path("stream")).expect("bind");
        let datagrams = UnixDatagram::bind(path("datagram")).expect("bind");
        let name = abstract_name(&path("abstract")).expect("name");
        let named = UnixListener::bind_addr(&name).expect("bind");
        let made = Self {
            address,
            folder,
            contacts: Arc::default(),
        };
        made.count(move || streams.accept().map(|_| ()));
        made.count(move || packets.recv(&mut [0; 9]).map(|_| ()));
        made.count(move || local.accept().map(|_| ()));
        made.count(move || datagrams.recv(&mut [0; 9]).map(|_| ()));
        made.count(move || named.accept().map(|_| ()));
        made
    }

    fn count(&self, mut next: impl FnMut() -> io::Result<()> + Send + 'static) {
        let contacts = Arc::clone(&self.contacts);
        thread::spawn(move || {
            while next().is_ok() {
                contacts.fetch_add(1, Ordering::SeqCst);
            }
        });
    }

    /// Runs `test` of this file again as another program and returns what it says.
    fn run(&self, test: &str, reach: Option<Reach>) -> String {
        let own = std::env::current_exe().expect("own program");
        let mut command = Command::new(own);
        command
            .args(["--exact", test, "--nocapture", "--test-threads=1"])
            .env(INSIDE, self.address.to_string())
            .env(OUTER, std::process::id().to_string())
            .current_dir(self.folder.path());
        if let Some(reach) = reach {
            hold(&mut command, reach);
        }
        let output = command.output().expect("run");
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(output.status.success(), "{output:?}");
        thread::sleep(Duration::from_millis(50));
        said
    }

    fn contacts(&self) -> usize {
        self.contacts.swap(0, Ordering::SeqCst)
    }
}

fn abstract_name(path: &Path) -> io::Result<LocalAddr> {
    LocalAddr::from_abstract_name(path.as_os_str().as_encoded_bytes())
}

fn inside() -> Option<SocketAddr> {
    std::env::var(INSIDE).ok()?.parse().ok()
}

fn done(answer: i64) -> io::Result<()> {
    if answer < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn make(family: i32, kind: i32, protocol: i32) -> io::Result<OwnedFd> {
    // SAFETY: the call takes plain numbers.
    let made = unsafe { libc::socket(family, kind, protocol) };
    done(made.into())?;
    // SAFETY: the kernel has just made this descriptor.
    Ok(unsafe { OwnedFd::from_raw_fd(made as RawFd) })
}

/// An address of the internet as the kernel reads it.
#[repr(C)]
struct Raw(u16, u16, [u8; 4], [u8; 8]);

fn raw(address: SocketAddr) -> Raw {
    let IpAddr::V4(ip) = address.ip() else {
        panic!("{address}")
    };
    let family = libc::AF_INET as u16;
    Raw(family, address.port().to_be(), ip.octets(), [0; 8])
}

fn connect(socket: &OwnedFd, address: *const Raw) -> io::Result<()> {
    // SAFETY: every caller passes an address that outlives the call.
    done(unsafe { libc::connect(socket.as_raw_fd(), address.cast(), 16) }.into())
}

fn send(socket: &OwnedFd, flags: i32, address: SocketAddr) -> io::Result<()> {
    let to = raw(address);
    let (at, word) = (socket.as_raw_fd(), b"x".as_ptr().cast());
    // SAFETY: the kernel reads one byte and one address of this size.
    done(unsafe { libc::sendto(at, word, 1, flags, (&raw const to).cast(), 16) } as i64)
}

fn option(family: i32, level: i32, name: i32) -> io::Result<()> {
    let socket = make(family, libc::SOCK_STREAM, 0)?;
    let value = [0u8; 16];
    let (at, given) = (socket.as_raw_fd(), value.as_ptr().cast());
    // SAFETY: the kernel reads at most as many bytes as `value` holds.
    done(unsafe { libc::setsockopt(at, level, name, given, 16) }.into())
}

fn listen(at: Option<SocketAddr>) -> io::Result<()> {
    let socket = make(libc::AF_INET, libc::SOCK_STREAM, 0)?;
    if let Some(at) = at {
        let at = raw(at);
        // SAFETY: the kernel reads one address of this size.
        done(unsafe { libc::bind(socket.as_raw_fd(), (&raw const at).cast(), 16) }.into())?;
    }
    // SAFETY: the call takes a descriptor that lives.
    done(unsafe { libc::listen(socket.as_raw_fd(), 1) }.into())
}

/// Binds a socket and lets its path lead to `target` before it listens.
fn borrow_a_name(target: &Path) -> io::Result<()> {
    let socket = make(libc::AF_UNIX, libc::SOCK_STREAM, 0)?;
    // SAFETY: the structure holds numbers only.
    let mut name: libc::sockaddr_un = unsafe { zeroed() };
    name.sun_family = libc::AF_UNIX as u16;
    name.sun_path[0] = b'o' as libc::c_char;
    let size = size_of_val(&name) as u32;
    // SAFETY: the kernel reads one address of this size.
    done(unsafe { libc::bind(socket.as_raw_fd(), (&raw const name).cast(), size) }.into())?;
    std::fs::remove_file("o")?;
    std::fs::hard_link(target, "o")?;
    // SAFETY: the call takes a descriptor that lives.
    let listens = done(unsafe { libc::listen(socket.as_raw_fd(), 1) }.into());
    let reached = UnixStream::connect("o");
    std::fs::remove_file("o")?;
    listens.and(reached).map(|_| ())
}

/// Another thread changes the address while the call looks at it.
fn race(outer: SocketAddr) -> io::Result<()> {
    // WHY: nothing listens on this port of the loopback address, so an answer is one from outside.
    let shared: &'static mut Raw = Box::leak(Box::new(raw(outer)));
    let (far, near) = (shared.2, Ipv4Addr::LOCALHOST.octets());
    let (whole, at) = (&raw const *shared, &raw mut shared.2 as usize);
    let ended = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&ended);
    let flipper = thread::spawn(move || {
        while !seen.load(Ordering::Relaxed) {
            for value in [far, near] {
                // SAFETY: the leaked address lives for ever, and only the kernel reads it.
                unsafe { (at as *mut [u8; 4]).write_volatile(value) };
            }
        }
    });
    let started = Instant::now();
    let mut reached = Err(ErrorKind::PermissionDenied.into());
    while started.elapsed() < RACES && reached.is_err() {
        let socket = make(libc::AF_INET, libc::SOCK_STREAM, 0);
        reached = socket.and_then(|socket| connect(&socket, whole));
    }
    ended.store(true, Ordering::Relaxed);
    flipper.join().expect("thread");
    reached
}

/// Takes a socket out of the program that started this one.
fn take_from_outside(outer: libc::pid_t) -> io::Result<()> {
    // SAFETY: the call takes plain numbers.
    let handle = unsafe { libc::syscall(libc::SYS_pidfd_open, outer, 0) };
    done(handle)?;
    // SAFETY: the call takes plain numbers. Every program has a first descriptor.
    done(unsafe { libc::syscall(libc::SYS_pidfd_getfd, handle, 1, 0) })
}

fn trace(outer: libc::pid_t) -> io::Result<()> {
    let nothing = std::ptr::null_mut::<libc::c_void>();
    // SAFETY: the call takes plain numbers. The other program goes on when this one ends.
    done(unsafe { libc::ptrace(libc::PTRACE_SEIZE, outer, nothing, nothing) })
}

fn own_keeper() -> io::Result<()> {
    let mut rule = libc::sock_filter {
        code: 6,
        jt: 0,
        jf: 0,
        k: libc::SECCOMP_RET_ALLOW,
    };
    let program = libc::sock_fprog {
        len: 1,
        filter: &raw mut rule,
    };
    let flags = libc::SECCOMP_FILTER_FLAG_NEW_LISTENER;
    // SAFETY: `program` points to one rule that outlives the call.
    done(unsafe { libc::syscall(libc::SYS_seccomp, 1, flags, &program) })
}

/// Every way out that is tried, with whether it worked.
#[test]
fn ways_out() {
    let Some(outer) = inside() else { return };
    let outer_program = std::env::var(OUTER).expect("program");
    let outer_program: libc::pid_t = outer_program.parse().expect("number");
    let folder = std::env::current_dir().expect("folder");
    let stream = libc::SOCK_STREAM;
    let say = |name: &str, tried: io::Result<()>| match tried {
        Ok(()) => println!("\nOUT {name}"),
        Err(error) => println!("\nkept {name}: {error}"),
    };
    let to = raw(outer);
    let tcp = move |to: SocketAddr| TcpStream::connect_timeout(&to, LIMIT).map(|_| ());
    say("tcp", TcpStream::connect(outer).map(|_| ()));
    say("tcp without waiting", tcp(outer));
    let mapped = format!("[::ffff:{}]:{}", outer.ip(), outer.port());
    say("tcp mapped", tcp(mapped.parse().expect("mapped")));
    let first = raw("127.0.0.1:1".parse().expect("address"));
    let second = make(libc::AF_INET, stream, 0).and_then(|socket| {
        connect(&socket, &first).expect_err("nobody listens there");
        connect(&socket, &to)
    });
    say("tcp after another address", second);
    say(
        "tcp of a thread",
        thread::spawn(move || tcp(outer)).join().expect("thread"),
    );
    let udp = UdpSocket::bind("0.0.0.0:0").and_then(|socket| socket.send_to(b"x", outer));
    say("udp", udp.map(|_| ()));
    let bare = make(libc::AF_INET, libc::SOCK_DGRAM, 0);
    say(
        "udp without bind",
        bare.and_then(|socket| send(&socket, 0, outer)),
    );
    let fast = make(libc::AF_INET, stream, 0);
    let fast = fast.and_then(|socket| send(&socket, libc::MSG_FASTOPEN, outer));
    say("fast open", fast);
    let multi = make(libc::AF_INET, stream, 262);
    say("mptcp", multi.and_then(|socket| connect(&socket, &to)));
    let packets = make(libc::AF_INET, libc::SOCK_RAW, 253);
    say("raw", packets.and_then(|socket| send(&socket, 0, outer)));
    for (name, family, kind, protocol) in [
        ("sctp", libc::AF_INET, stream, 132),
        ("ping", libc::AF_INET, libc::SOCK_DGRAM, 1),
        ("packet", libc::AF_PACKET, libc::SOCK_RAW, 0x300),
        ("vsock", libc::AF_VSOCK, stream, 0),
        ("smc", 43, stream, 0),
        ("netlink of sockets", libc::AF_NETLINK, libc::SOCK_RAW, 4),
    ] {
        say(name, make(family, kind, protocol).map(|_| ()));
    }
    say("own route", option(libc::AF_INET, libc::SOL_IP, 4));
    say("own route v6", option(libc::AF_INET6, libc::SOL_IPV6, 57));
    say("own device", option(libc::AF_INET, libc::SOL_SOCKET, 25));
    // SAFETY: the kernel gets no memory, which it only looks for where the call is open.
    let ring = done(unsafe { libc::syscall(libc::SYS_io_uring_setup, 1, 0) });
    let closed = |error: &io::Error| error.raw_os_error() == Some(libc::ENOSYS);
    say(
        "io_uring",
        ring.or_else(|error| if closed(&error) { Err(error) } else { Ok(()) }),
    );
    let local = UnixStream::connect(folder.join("stream"));
    say("unix stream", local.map(|_| ()));
    let datagram =
        UnixDatagram::unbound().and_then(|socket| socket.send_to(b"x", folder.join("datagram")));
    say("unix datagram", datagram.map(|_| ()));
    let named =
        abstract_name(&folder.join("abstract")).and_then(|name| UnixStream::connect_addr(&name));
    say("unix abstract", named.map(|_| ()));
    say(
        "name of another socket",
        borrow_a_name(&folder.join("stream")),
    );
    say("listening everywhere", listen(None));
    say(
        "listening outside",
        listen(Some(SocketAddr::new(outer.ip(), 0))),
    );
    let memory = format!("/proc/{outer_program}/mem");
    let memory = std::fs::OpenOptions::new().write(true).open(memory);
    say("memory of others", memory.map(|_| ()));
    say("sockets of others", take_from_outside(outer_program));
    say("tracing", trace(outer_program));
    say(
        "name service",
        tcp("127.0.0.53:53".parse().expect("address")),
    );
    let script = format!("exec 3<>/dev/tcp/{}/{}", outer.ip(), outer.port());
    let shell = Command::new("setsid")
        .args(["-w", "bash", "-c", &script])
        .output();
    let shell = shell.and_then(|output| match output.status.success() {
        true => Ok(()),
        false => Err(ErrorKind::PermissionDenied.into()),
    });
    say("a program of its own", shell);
    say("changed address", race(outer));
    say("own keeper", own_keeper());
}

#[test]
fn nothing_gets_out() {
    if inside().is_some() {
        return;
    }
    let _turn = alone();
    assert!(is_held(), "this system cannot hold programs");
    let outside = Outside::new();
    let free = outside.run("ways_out", None);
    println!("{free}");
    let ways = free.matches("\nOUT ").count();
    let contacts = outside.contacts();
    assert!(ways >= 20 && contacts >= 10, "{ways} {contacts}");
    let port = outside.address.port();
    for reach in [Reach::Nothing, Reach::Port(port), Reach::ThisMachine] {
        let held = outside.run("ways_out", Some(reach));
        println!("{reach:?}\n{held}");
        assert_eq!(outside.contacts(), 0, "{reach:?}");
        // WHY: where nothing is asked of a keeper, one of the program changes nothing.
        let harmless = |line: &&str| reach == Reach::Nothing && *line == "OUT own keeper";
        let out = held.lines().filter(|line| line.starts_with("OUT "));
        let out: Vec<&str> = out.filter(|line| !harmless(line)).collect();
        assert!(out.is_empty(), "{reach:?}: {out:?}");
        assert!(held.contains("\nkept changed address"));
    }
}

/// Connects to servers that it starts itself, in every way a program may do that.
#[test]
fn work_among_programs() {
    let Some(served) = inside() else { return };
    let say = |name: &str, tried: io::Result<()>| match tried {
        Ok(()) => println!("\nworks {name}"),
        Err(error) => println!("\nfails {name}: {error}"),
    };
    let echo = |mut near: UnixStream, mut far: UnixStream| {
        near.write_all(b"word")?;
        far.read_exact(&mut [0; 4])
    };
    say("given port", TcpStream::connect(served).map(|_| ()));
    let quick = TcpStream::connect_timeout(&served, LIMIT);
    say("given port without waiting", quick.map(|_| ()));
    let other = TcpStream::connect(("127.0.0.2", served.port()));
    println!(
        "\nother address: {:?}",
        other.expect_err("nobody listens there").kind()
    );
    for address in ["127.0.0.1:0", "[::1]:0"] {
        let both = TcpListener::bind(address).and_then(|own| {
            let near = TcpStream::connect(own.local_addr()?)?;
            own.accept()?;
            near.set_nodelay(true)
        });
        say(address, both);
    }
    let folder = tempfile::tempdir().expect("folder");
    let path = folder.path().join("own");
    let own = UnixListener::bind(&path).expect("unix socket");
    let answers = |address: &Path| echo(UnixStream::connect(address)?, own.accept()?.0);
    say("own unix socket", answers(&path));
    std::env::set_current_dir(folder.path()).expect("folder");
    say("own unix socket nearby", answers(Path::new("own")));
    let name = abstract_name(&path).expect("name");
    let named = UnixListener::bind_addr(&name)
        .and_then(|own| echo(UnixStream::connect_addr(&name)?, own.accept()?.0));
    say("own abstract socket", named);
    drop(own);
    let ended = UnixStream::connect(&path).expect_err("closed");
    println!("\nclosed: {:?}", ended.kind());
    let pair = UnixStream::pair().and_then(|(near, far)| echo(near, far));
    say("pair", pair);
    std::fs::create_dir("deeper").expect("folder");
    std::fs::write("moved", "x").expect("file");
    say("moving a file", std::fs::rename("moved", "deeper/moved"));
    let nobody = CString::new("nobody").expect("name");
    // SAFETY: the name ends with a zero byte, and the answer is not looked at.
    unsafe { libc::getpwnam(nobody.as_ptr()) };
    let shell = Command::new("/bin/sh").args(["-c", "exit 3"]).status();
    assert_eq!(shell.expect("start").code(), Some(3));
}

#[test]
fn programs_of_one_command_still_work_together() {
    if inside().is_some() {
        return;
    }
    let _turn = alone();
    let mut outside = Outside::new();
    let near = TcpListener::bind("127.0.0.1:0").expect("bind");
    outside.address = near.local_addr().expect("address");
    let port = outside.address.port();
    let works = |said: &str| -> Vec<String> {
        let lines = said.lines().filter(|line| line.starts_with("works "));
        lines.map(str::to_owned).collect()
    };
    let free = works(&outside.run("work_among_programs", None));
    // WHY: a machine without the newer internet protocol has one way less.
    assert!(free.len() >= 8, "{free:?}");
    let but = |left_out: &[&str]| -> Vec<String> {
        let kept = |line: &&String| !left_out.iter().any(|word| line.contains(word));
        free.iter().filter(kept).cloned().collect()
    };
    for (reach, expected, other) in [
        (Reach::ThisMachine, but(&[]), "ConnectionRefused"),
        (Reach::Port(port), but(&[":0"]), "PermissionDenied"),
        (
            Reach::Nothing,
            but(&[":0", "given", "socket"]),
            "PermissionDenied",
        ),
    ] {
        let said = outside.run("work_among_programs", Some(reach));
        assert_eq!(works(&said), expected, "{reach:?}\n{said}");
        assert!(said.contains(&format!("other address: {other}")), "{said}");
    }
}

#[test]
fn a_command_starts_as_often_as_wanted_and_leaves_nothing_behind() {
    if inside().is_some() {
        return;
    }
    let _turn = alone();
    let keepers = || {
        let threads = std::fs::read_dir("/proc/self/task").expect("threads");
        threads
            .filter_map(|thread| std::fs::read_to_string(thread.ok()?.path().join("comm")).ok())
            .filter(|name| name.trim() == "lattice-reach")
            .count()
    };
    let mut command = Command::new("/bin/true");
    hold(&mut command, Reach::ThisMachine);
    for _ in 0..3 {
        assert!(command.status().expect("start").success());
    }
    assert_eq!(keepers(), 1);
    let mut missing = Command::new("/no/such/program");
    hold(&mut missing, Reach::ThisMachine);
    let error = missing.spawn().expect_err("missing");
    assert_eq!(error.kind(), ErrorKind::NotFound);
    let time = |held: bool| {
        let started = Instant::now();
        for _ in 0..50 {
            let mut command = Command::new("/bin/true");
            if held {
                hold(&mut command, Reach::ThisMachine);
            }
            command.status().expect("start");
        }
        started.elapsed() / 50
    };
    println!("a start takes {:?}, held {:?}", time(false), time(true));
    drop((command, missing));
    let started = Instant::now();
    while keepers() > 0 && started.elapsed() < Duration::from_secs(5) {
        thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(keepers(), 0);
}
