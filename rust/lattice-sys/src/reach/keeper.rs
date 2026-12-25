//! Answers `connect` and `listen` of held programs by making the call for them.

use std::collections::HashMap;
use std::io;
use std::mem::{size_of, zeroed};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread;

use super::sockets::{Address, Listening, LocalName, Socket, Theirs};
use super::{done, Reach};

/// A keeper needs no more, and each command that is started has one.
const STACK: usize = 256 * 1024;
/// Calls that wait for the other end at the same time.
const MOST_WAITING: usize = 64;
/// Unix sockets of one program that others of it can reach.
const MOST_LOCAL: usize = 128;
const DNS: u16 = 53;

type Answer = Result<(), i32>;

fn code(error: &io::Error) -> i32 {
    error.raw_os_error().unwrap_or(libc::EIO)
}

/// Serves the programs of one command. It ends with the last of them.
pub(super) struct Keeper {
    reach: Reach,
    channel: OwnedFd,
    listeners: Vec<Arc<OwnedFd>>,
    local: HashMap<LocalName, Listening>,
    waiting: Arc<AtomicUsize>,
}

impl Keeper {
    /// Starts a keeper and returns the end of its channel for the new process.
    pub(super) fn start(reach: Reach) -> io::Result<OwnedFd> {
        let mut ends = [0; 2];
        let kind = libc::SOCK_SEQPACKET | libc::SOCK_CLOEXEC;
        // SAFETY: the kernel writes two descriptors to `ends`.
        done(unsafe { libc::socketpair(libc::AF_UNIX, kind, 0, ends.as_mut_ptr()) }.into())?;
        // SAFETY: both descriptors are new and belong to nobody else.
        let (channel, theirs) =
            unsafe { (OwnedFd::from_raw_fd(ends[0]), OwnedFd::from_raw_fd(ends[1])) };
        let mut keeper = Self {
            reach,
            channel,
            listeners: Vec::new(),
            local: HashMap::new(),
            waiting: Arc::default(),
        };
        thread::Builder::new()
            .name("lattice-reach".into())
            .stack_size(STACK)
            .spawn(move || keeper.serve())?;
        Ok(theirs)
    }

    fn serve(&mut self) {
        let mut open = true;
        while open || !self.listeners.is_empty() {
            let watched = |fd: RawFd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            // WHY: a negative number is skipped by the kernel.
            let channel = if open { self.channel.as_raw_fd() } else { -1 };
            let mut ready = vec![watched(channel)];
            ready.extend(self.listeners.iter().map(|one| watched(one.as_raw_fd())));
            // SAFETY: `ready` holds as many entries as the call is told.
            let count = unsafe { libc::poll(ready.as_mut_ptr(), ready.len() as libc::nfds_t, -1) };
            if count < 0 {
                if io::Error::last_os_error().kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return;
            }
            for (listener, entry) in self.listeners.clone().iter().zip(&ready[1..]) {
                if entry.revents & libc::POLLIN != 0 {
                    self.answer_next(listener);
                }
            }
            let mut ended = ready[1..]
                .iter()
                .map(|entry| entry.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL) != 0);
            self.listeners.retain(|_| !ended.next().unwrap_or(false));
            if ready[0].revents != 0 {
                match take_over(self.channel.as_raw_fd()) {
                    Ok(Some(listener)) => self.listeners.push(Arc::new(listener)),
                    Ok(None) => open = false,
                    Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                    Err(_) => open = false,
                }
            }
        }
    }

    fn answer_next(&mut self, listener: &Arc<OwnedFd>) {
        // SAFETY: the structure holds numbers only, and the kernel asks for it to be zero.
        let mut request: libc::seccomp_notif = unsafe { zeroed() };
        // SAFETY: the kernel writes one structure of this type.
        let got = unsafe {
            libc::ioctl(
                listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_RECV as _,
                &mut request,
            )
        };
        if got < 0 {
            // WHY: the program was killed between the two calls, or a signal came first.
            return;
        }
        let ask = Ask {
            listener: Arc::clone(listener),
            id: request.id,
        };
        match self.act(&ask, &request) {
            Ok(Some(call)) => self.wait_for(ask, call),
            Ok(None) => ask.reply(Ok(())),
            Err(error) => ask.reply(Err(error)),
        }
    }

    /// Does what is asked, or returns the call that has to wait for the other end.
    fn act(&mut self, ask: &Ask, request: &libc::seccomp_notif) -> Result<Option<Call>, i32> {
        let given = &request.data.args;
        let theirs = Theirs::open(request.pid).map_err(|error| code(&error))?;
        let socket = theirs
            .socket(given[0] as RawFd)
            .map_err(|error| code(&error))?;
        if i64::from(request.data.nr) == libc::SYS_listen {
            ask.still_waits()?;
            return self
                .listen(&theirs, &socket, given[1] as i32)
                .map(|()| None);
        }
        let address = theirs
            .address(given[1], given[2] as u32)
            .map_err(|error| code(&error))?;
        let target = self.admit(&theirs, address)?;
        ask.still_waits()?;
        let call = Call { socket, target };
        if call.socket.waits() && !matches!(call.target, Address::Nowhere) {
            return Ok(Some(call));
        }
        call.make().map(|()| None)
    }

    fn listen(&mut self, theirs: &Theirs, socket: &Socket, backlog: i32) -> Answer {
        match socket.family().map_err(|error| code(&error))? {
            libc::AF_UNIX => {
                socket.listen(backlog).map_err(|error| code(&error))?;
                if self.local.len() >= MOST_LOCAL {
                    self.local.retain(|_, listening| listening.lives());
                }
                // WHY: a socket that cannot be recognised later is one nobody can reach.
                if let Ok(Some((name, listening))) = theirs.listening(socket) {
                    if self.local.len() < MOST_LOCAL {
                        self.local.insert(name, listening);
                    }
                }
                Ok(())
            }
            libc::AF_INET | libc::AF_INET6 => {
                let here = socket.local().map_err(|error| code(&error))?;
                let own = here.is_some_and(|address| loopback(address).is_some());
                if self.reach != Reach::ThisMachine || !own {
                    return Err(libc::EACCES);
                }
                socket.listen(backlog).map_err(|error| code(&error))
            }
            _ => Err(libc::EACCES),
        }
    }

    /// The address to connect to, which is the given one without anything that leads elsewhere.
    fn admit(&self, theirs: &Theirs, given: Address) -> Result<Address, i32> {
        match given {
            Address::Nowhere => Ok(Address::Nowhere),
            Address::Internet(address) => {
                let inside = loopback(address).ok_or(libc::EACCES)?;
                let open = match self.reach {
                    Reach::Nothing => false,
                    // WHY: the resolver of the system listens here and asks the outside.
                    Reach::ThisMachine => inside.port() != DNS,
                    Reach::Port(port) => {
                        inside.port() == port && inside.ip().to_canonical() == Ipv4Addr::LOCALHOST
                    }
                };
                open.then_some(Address::Internet(inside))
                    .ok_or(libc::EACCES)
            }
            Address::Named(name) => {
                let known = self.local.get(&LocalName::Abstract(name.clone()));
                known
                    .filter(|listening| listening.lives())
                    .map(|_| Address::Named(name))
                    .ok_or(libc::EACCES)
            }
            Address::Path(path) => {
                let found = theirs.target(&path).map_err(|error| code(&error))?;
                let known = self.local.get(&found);
                known.and_then(Listening::path).ok_or(libc::EACCES)
            }
            Address::Other => Err(libc::EAFNOSUPPORT),
        }
    }

    fn wait_for(&self, ask: Ask, call: Call) {
        let waiting = Arc::clone(&self.waiting);
        if waiting.fetch_add(1, Ordering::SeqCst) >= MOST_WAITING {
            waiting.fetch_sub(1, Ordering::SeqCst);
            return ask.reply(Err(libc::EAGAIN));
        }
        let listener = Arc::clone(&ask.listener);
        let id = ask.id;
        let started = thread::Builder::new()
            .name("lattice-connect".into())
            .stack_size(STACK)
            .spawn(move || {
                ask.reply(call.make());
                waiting.fetch_sub(1, Ordering::SeqCst);
            });
        if started.is_err() {
            self.waiting.fetch_sub(1, Ordering::SeqCst);
            Ask { listener, id }.reply(Err(libc::EAGAIN));
        }
    }
}

struct Call {
    socket: Socket,
    target: Address,
}

impl Call {
    fn make(self) -> Answer {
        self.socket
            .connect(&self.target)
            .map_err(|error| code(&error))
    }
}

/// A call that a thread of the program waits for.
struct Ask {
    listener: Arc<OwnedFd>,
    id: u64,
}

impl Ask {
    /// Makes sure that what was looked up belongs to the thread that asked, not to a later one.
    fn still_waits(&self) -> Answer {
        // SAFETY: the kernel reads one number.
        let valid = unsafe {
            libc::ioctl(
                self.listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_ID_VALID as _,
                &self.id,
            )
        };
        if valid == 0 {
            Ok(())
        } else {
            Err(libc::EINTR)
        }
    }

    fn reply(self, answer: Answer) {
        let mut reply = libc::seccomp_notif_resp {
            id: self.id,
            val: 0,
            error: answer.err().map_or(0, |code| -code),
            flags: 0,
        };
        // WHY: a caller that was killed meanwhile needs no answer, so the result is not read.
        // SAFETY: the kernel reads one structure of this type.
        unsafe {
            libc::ioctl(
                self.listener.as_raw_fd(),
                libc::SECCOMP_IOCTL_NOTIF_SEND as _,
                &mut reply,
            );
        }
    }
}

/// The same place on this machine, or nothing if the address leads elsewhere.
fn loopback(address: SocketAddr) -> Option<SocketAddr> {
    let port = address.port();
    match address {
        SocketAddr::V4(v4) if v4.ip().is_unspecified() => {
            Some(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), port))
        }
        SocketAddr::V4(v4) => v4.ip().is_loopback().then_some(address),
        SocketAddr::V6(v6) => {
            let ip = match v6.ip().to_ipv4_mapped() {
                Some(mapped) if mapped.is_unspecified() => Ipv4Addr::LOCALHOST.to_ipv6_mapped(),
                Some(mapped) if mapped.is_loopback() => *v6.ip(),
                None if v6.ip().is_unspecified() || v6.ip().is_loopback() => Ipv6Addr::LOCALHOST,
                _ => return None,
            };
            // WHY: this leaves out the flow and the interface that the program may have named.
            Some(SocketAddr::new(ip.into(), port))
        }
    }
}

const HEADER: usize = 64;

/// Room for the one descriptor of a message, laid out as the kernel wants it.
#[repr(C, align(8))]
struct Room([u8; HEADER]);

/// Sends `listener` to the keeper. It runs between fork and exec, so it allocates nothing.
pub(super) fn hand_over(channel: RawFd, listener: RawFd) -> io::Result<()> {
    let mut byte = [1u8];
    let mut part = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut room = Room([0; HEADER]);
    // SAFETY: the structure holds numbers and pointers, for which zero is valid.
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    message.msg_control = room.0.as_mut_ptr().cast();
    // SAFETY: both macros only calculate, and `room` is larger than one descriptor needs.
    unsafe {
        message.msg_controllen = libc::CMSG_SPACE(size_of::<RawFd>() as u32) as _;
        let header = libc::CMSG_FIRSTHDR(&message);
        (*header).cmsg_level = libc::SOL_SOCKET;
        (*header).cmsg_type = libc::SCM_RIGHTS;
        (*header).cmsg_len = libc::CMSG_LEN(size_of::<RawFd>() as u32) as _;
        libc::CMSG_DATA(header)
            .cast::<RawFd>()
            .write_unaligned(listener);
    }
    // SAFETY: `message` points to values that outlive the call.
    done(unsafe { libc::sendmsg(channel, &message, libc::MSG_NOSIGNAL) } as libc::c_long)?;
    Ok(())
}

/// Takes a listener from the channel, or nothing if nobody can send one any more.
fn take_over(channel: RawFd) -> io::Result<Option<OwnedFd>> {
    let mut byte = [0u8];
    let mut part = libc::iovec {
        iov_base: byte.as_mut_ptr().cast(),
        iov_len: 1,
    };
    let mut room = Room([0; HEADER]);
    // SAFETY: the structure holds numbers and pointers, for which zero is valid.
    let mut message: libc::msghdr = unsafe { zeroed() };
    message.msg_iov = &mut part;
    message.msg_iovlen = 1;
    message.msg_control = room.0.as_mut_ptr().cast();
    message.msg_controllen = HEADER as _;
    // SAFETY: `message` points to values that outlive the call.
    let got = unsafe { libc::recvmsg(channel, &mut message, libc::MSG_CMSG_CLOEXEC) };
    if done(got as libc::c_long)? == 0 {
        return Ok(None);
    }
    // SAFETY: the kernel filled `message`, and the header is checked before its data is read.
    let listener = unsafe {
        let header = libc::CMSG_FIRSTHDR(&message);
        if header.is_null() || (*header).cmsg_type != libc::SCM_RIGHTS {
            return Err(io::ErrorKind::InvalidData.into());
        }
        OwnedFd::from_raw_fd(libc::CMSG_DATA(header).cast::<RawFd>().read_unaligned())
    };
    Ok(Some(listener))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_this_machine_are_kept() {
        for (given, kept) in [
            ("127.0.0.1:80", Some("127.0.0.1:80")),
            ("127.9.0.1:80", Some("127.9.0.1:80")),
            ("0.0.0.0:80", Some("127.0.0.1:80")),
            ("[::]:80", Some("[::1]:80")),
            ("[::1%7]:80", Some("[::1]:80")),
            ("[::ffff:127.0.0.1]:80", Some("[::ffff:127.0.0.1]:80")),
            ("[::ffff:0.0.0.0]:80", Some("[::ffff:127.0.0.1]:80")),
            ("[::127.0.0.1]:80", None),
            ("[::ffff:10.0.0.1]:80", None),
            ("[fe80::1]:80", None),
            ("[64:ff9b::7f00:1]:80", None),
            ("128.0.0.1:80", None),
            ("169.254.169.254:80", None),
            ("255.255.255.255:80", None),
        ] {
            let found = loopback(given.parse().expect(given));
            assert_eq!(found.map(|address| address.to_string()).as_deref(), kept);
        }
    }
}
