//! The system calls that a held program keeps, as a seccomp filter.
//!
//! A block of the program starts with the value it is for and ends with an answer, so what
//! follows it still sees the value that was loaded before.

use libc::{c_long, sock_filter};

use super::Reach;

#[cfg(target_arch = "x86_64")]
const MACHINE: u32 = 0xc000_003e;
#[cfg(target_arch = "aarch64")]
const MACHINE: u32 = 0xc000_00b7;

/// System calls of the 32-bit ABI on the same machine carry this bit.
const X32: u32 = 0x4000_0000;
const LOAD: u16 = 0x20;
const MASK: u16 = 0x54;
const EQUAL: u16 = 0x15;
const AT_LEAST: u16 = 0x35;
const ANY_BIT: u16 = 0x45;
const ANSWER: u16 = 0x06;

const NUMBER: u32 = 0;
const ARCHITECTURE: u32 = 4;
const ARGUMENTS: u32 = 16;

const STREAM: u32 = libc::SOCK_STREAM as u32;
const PACKETS: u32 = libc::SOCK_SEQPACKET as u32;
const MPTCP: u32 = 262;
const FAST_OPEN: u32 = libc::MSG_FASTOPEN as u32;

/// Options that lead a connection away from the address it was opened to.
const DETOURS: [(i32, &[u32]); 3] = [
    // WHY: IP_OPTIONS and IP_UNICAST_IF.
    (libc::SOL_IP, &[4, 50]),
    // WHY: IPV6_2292PKTOPTIONS, FLOWLABEL_MGR, RTHDRDSTOPTS, RTHDR and UNICAST_IF.
    (libc::SOL_IPV6, &[6, 32, 55, 57, 76]),
    // WHY: SO_BINDTODEVICE and SO_BINDTOIFINDEX.
    (libc::SOL_SOCKET, &[25, 62]),
];

/// What the filter leaves to others.
#[derive(Debug, Clone, Copy)]
pub(super) struct Duties {
    /// A keeper answers `connect` and `listen`.
    pub kept: bool,
    /// Landlock keeps the memory and files of programs outside the tree closed.
    pub walled: bool,
}

type Rules = Vec<sock_filter>;

fn rule(code: u16, yes: u8, no: u8, value: u32) -> sock_filter {
    sock_filter {
        code,
        jt: yes,
        jf: no,
        k: value,
    }
}

fn load(argument: u32) -> Rules {
    // WHY: every argument looked at is an int, which is the low half on both architectures.
    vec![rule(LOAD, 0, 0, ARGUMENTS + 8 * argument)]
}

fn kind() -> Rules {
    let mut rules = load(1);
    rules.push(rule(MASK, 0, 0, 0xf));
    rules
}

fn allow() -> Rules {
    vec![rule(ANSWER, 0, 0, libc::SECCOMP_RET_ALLOW)]
}

fn refuse(error: i32) -> Rules {
    vec![rule(ANSWER, 0, 0, libc::SECCOMP_RET_ERRNO | error as u32)]
}

fn guarded(code: u16, value: u32, body: Rules) -> Rules {
    let mut rules = vec![rule(code, 0, body.len() as u8, value)];
    rules.extend(body);
    rules
}

fn when(value: u32, body: Rules) -> Rules {
    guarded(EQUAL, value, body)
}

fn only(kinds: &[u32], error: i32) -> Rules {
    let mut rules = kind();
    for kind in kinds {
        rules.extend(when(*kind, allow()));
    }
    rules.extend(refuse(error));
    rules
}

fn call(number: c_long, body: Rules) -> Rules {
    when(number as u32, body)
}

fn socket(reach: Reach) -> Rules {
    let internet = || {
        if reach == Reach::Nothing {
            return refuse(libc::EACCES);
        }
        let mut rules = load(2);
        rules.extend(when(MPTCP, refuse(libc::EPROTONOSUPPORT)));
        for protocol in [0, libc::IPPROTO_TCP as u32] {
            rules.extend(when(protocol, only(&[STREAM], libc::EACCES)));
        }
        rules.extend(refuse(libc::EACCES));
        rules
    };
    let mut routes = load(2);
    routes.extend(when(libc::NETLINK_ROUTE as u32, allow()));
    routes.extend(refuse(libc::EPROTONOSUPPORT));

    let mut rules = load(0);
    rules.extend(when(libc::AF_INET as u32, internet()));
    rules.extend(when(libc::AF_INET6 as u32, internet()));
    let local = only(&[STREAM, PACKETS], libc::EACCES);
    rules.extend(when(libc::AF_UNIX as u32, local));
    rules.extend(when(libc::AF_NETLINK as u32, routes));
    rules.extend(refuse(libc::EAFNOSUPPORT));
    rules
}

fn pair() -> Rules {
    let mut rules = load(0);
    let local = only(&[STREAM, PACKETS], libc::EACCES);
    rules.extend(when(libc::AF_UNIX as u32, local));
    rules.extend(refuse(libc::EAFNOSUPPORT));
    rules
}

fn options() -> Rules {
    let mut rules = load(1);
    for (level, names) in DETOURS {
        let mut body = load(2);
        for name in names {
            body.extend(when(*name, refuse(libc::EACCES)));
        }
        body.extend(allow());
        rules.extend(when(level as u32, body));
    }
    rules.extend(allow());
    rules
}

fn without(argument: u32, bits: u32, error: i32) -> Rules {
    let mut rules = load(argument);
    rules.extend(guarded(ANY_BIT, bits, refuse(error)));
    rules.extend(allow());
    rules
}

pub(super) fn rules(reach: Reach, duties: Duties) -> Rules {
    let ask = || vec![rule(ANSWER, 0, 0, libc::SECCOMP_RET_USER_NOTIF)];
    let mut rules = vec![
        rule(LOAD, 0, 0, ARCHITECTURE),
        rule(EQUAL, 1, 0, MACHINE),
        rule(ANSWER, 0, 0, libc::SECCOMP_RET_KILL_PROCESS),
        rule(LOAD, 0, 0, NUMBER),
    ];
    rules.extend(guarded(AT_LEAST, X32, refuse(libc::ENOSYS)));
    rules.extend(call(libc::SYS_socket, socket(reach)));
    rules.extend(call(libc::SYS_socketpair, pair()));
    if reach == Reach::Nothing {
        rules.extend(call(libc::SYS_connect, refuse(libc::EACCES)));
    } else if duties.kept {
        rules.extend(call(libc::SYS_connect, ask()));
        rules.extend(call(libc::SYS_listen, ask()));
        let listener = libc::SECCOMP_FILTER_FLAG_NEW_LISTENER as u32;
        rules.extend(call(libc::SYS_seccomp, without(1, listener, libc::EBUSY)));
    }
    rules.extend(call(libc::SYS_sendto, without(3, FAST_OPEN, libc::EACCES)));
    rules.extend(call(libc::SYS_sendmsg, without(2, FAST_OPEN, libc::EACCES)));
    rules.extend(call(
        libc::SYS_sendmmsg,
        without(3, FAST_OPEN, libc::EACCES),
    ));
    rules.extend(call(libc::SYS_setsockopt, options()));
    for number in [
        libc::SYS_io_uring_setup,
        libc::SYS_add_key,
        libc::SYS_request_key,
        libc::SYS_keyctl,
    ] {
        rules.extend(call(number, refuse(libc::ENOSYS)));
    }
    if !duties.walled {
        for number in [
            libc::SYS_ptrace,
            libc::SYS_process_vm_readv,
            libc::SYS_process_vm_writev,
            libc::SYS_pidfd_getfd,
        ] {
            rules.extend(call(number, refuse(libc::EPERM)));
        }
    }
    rules.extend(allow());
    rules
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALLOW: u32 = libc::SECCOMP_RET_ALLOW;
    const ASK: u32 = libc::SECCOMP_RET_USER_NOTIF;
    const KEPT: Duties = Duties {
        kept: true,
        walled: true,
    };

    fn error(code: i32) -> u32 {
        libc::SECCOMP_RET_ERRNO | code as u32
    }

    /// Runs the filter as the kernel does.
    fn run(rules: &[sock_filter], machine: u32, number: u32, arguments: [u32; 4]) -> u32 {
        let (mut at, mut value) = (0, 0u32);
        loop {
            let rule = rules[at];
            at += 1;
            let holds = match rule.code {
                LOAD => {
                    value = match rule.k {
                        NUMBER => number,
                        ARCHITECTURE => machine,
                        place => arguments[((place - ARGUMENTS) / 8) as usize],
                    };
                    continue;
                }
                MASK => {
                    value &= rule.k;
                    continue;
                }
                EQUAL => value == rule.k,
                AT_LEAST => value >= rule.k,
                ANY_BIT => value & rule.k != 0,
                ANSWER => return rule.k,
                other => panic!("code {other}"),
            };
            at += usize::from(if holds { rule.jt } else { rule.jf });
        }
    }

    fn ask(reach: Reach, duties: Duties, number: c_long, arguments: [u32; 4]) -> u32 {
        run(&rules(reach, duties), MACHINE, number as u32, arguments)
    }

    #[test]
    fn only_streams_to_this_machine_can_be_made() {
        let close = libc::SOCK_CLOEXEC as u32;
        for (reach, stream) in [
            (Reach::Nothing, error(libc::EACCES)),
            (Reach::ThisMachine, ALLOW),
            (Reach::Port(9), ALLOW),
        ] {
            let socket = |family: i32, kind: u32, protocol: u32| {
                ask(
                    reach,
                    KEPT,
                    libc::SYS_socket,
                    [family as u32, kind | close, protocol, 0],
                )
            };
            for family in [libc::AF_INET, libc::AF_INET6] {
                assert_eq!(socket(family, STREAM, 0), stream);
                assert_eq!(socket(family, STREAM, 6), stream);
                for (kind, protocol) in [(2, 0), (3, 1), (2, 1), (1, 132), (3, 255)] {
                    assert_eq!(socket(family, kind, protocol), error(libc::EACCES));
                }
                assert_ne!(socket(family, STREAM, MPTCP), ALLOW);
            }
            assert_eq!(socket(libc::AF_UNIX, STREAM, 0), ALLOW);
            assert_eq!(socket(libc::AF_UNIX, 2, 0), error(libc::EACCES));
            assert_eq!(socket(libc::AF_NETLINK, 3, 0), ALLOW);
            assert_ne!(socket(libc::AF_NETLINK, 3, 4), ALLOW);
            for family in [libc::AF_PACKET, libc::AF_VSOCK, libc::AF_ALG, 43] {
                assert_eq!(socket(family, STREAM, 0), error(libc::EAFNOSUPPORT));
            }
        }
    }

    #[test]
    fn a_keeper_is_asked_only_where_there_is_one() {
        let connect = |reach, duties| ask(reach, duties, libc::SYS_connect, [0; 4]);
        assert_eq!(connect(Reach::Nothing, KEPT), error(libc::EACCES));
        assert_eq!(connect(Reach::Port(9), KEPT), ASK);
        let alone = Duties {
            kept: false,
            walled: false,
        };
        assert_eq!(connect(Reach::ThisMachine, alone), ALLOW);
        assert_eq!(ask(Reach::Nothing, KEPT, libc::SYS_ptrace, [0; 4]), ALLOW);
        let refused = error(libc::EPERM);
        assert_eq!(
            ask(Reach::Nothing, alone, libc::SYS_ptrace, [0; 4]),
            refused
        );
    }

    #[test]
    fn other_ways_out_are_closed() {
        let ask = |number, arguments| ask(Reach::ThisMachine, KEPT, number, arguments);
        let refused = error(libc::EACCES);
        assert_eq!(ask(libc::SYS_sendto, [0, 0, 0, FAST_OPEN | 1]), refused);
        assert_eq!(ask(libc::SYS_sendto, [0, 0, 0, 1]), ALLOW);
        assert_eq!(ask(libc::SYS_sendmsg, [0, 0, FAST_OPEN, 0]), refused);
        assert_eq!(ask(libc::SYS_sendmmsg, [0, 0, 1, FAST_OPEN]), refused);
        for (level, names) in DETOURS {
            for name in names {
                assert_eq!(
                    ask(libc::SYS_setsockopt, [3, level as u32, *name, 0]),
                    refused
                );
            }
        }
        assert_eq!(ask(libc::SYS_setsockopt, [3, 6, 1, 0]), ALLOW);
        assert_eq!(ask(libc::SYS_io_uring_setup, [0; 4]), error(libc::ENOSYS));
        assert_eq!(ask(libc::SYS_seccomp, [1, 8, 0, 0]), error(libc::EBUSY));
        assert_eq!(ask(libc::SYS_seccomp, [1, 1, 0, 0]), ALLOW);
        assert_eq!(ask(libc::SYS_read, [0; 4]), ALLOW);
        let rules = rules(Reach::ThisMachine, KEPT);
        assert_eq!(
            run(&rules, MACHINE, X32 | 41, [2, 1, 0, 0]),
            error(libc::ENOSYS)
        );
        assert_eq!(
            run(&rules, 0x4000_0003, 102, [0; 4]),
            libc::SECCOMP_RET_KILL_PROCESS
        );
    }
}
