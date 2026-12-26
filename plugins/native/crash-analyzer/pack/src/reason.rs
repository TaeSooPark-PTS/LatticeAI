//! Names and meanings of the ways a process ends.

use crate::model::{Reason, System};

pub const NOBODY_HANDLED: &str = "an exception that nobody handled";

const KOREAN: &[(&str, &str)] = &[
    (
        "an instruction that the processor does not know",
        "프로세서가 모르는 명령을 실행했습니다",
    ),
    (
        "a stop that the program or its language put there",
        "프로그램이나 언어가 넣어 둔 중단 지점에 닿았습니다",
    ),
    (
        "the program gave up by itself",
        "프로그램이 스스로 실행을 끝냈습니다",
    ),
    ("a division by zero", "0으로 나누었습니다"),
    (
        "a calculation without a result",
        "결과가 없는 계산을 했습니다",
    ),
    (
        "someone, often the system when memory runs out, stopped it",
        "다른 쪽에서, 흔히 메모리가 부족할 때 시스템이 강제로 끝냈습니다",
    ),
    (
        "memory that the file behind it does not have",
        "연결된 파일에 없는 메모리를 사용했습니다",
    ),
    (
        "memory that cannot be used in this way",
        "그렇게 쓸 수 없는 메모리를 사용했습니다",
    ),
    (
        "memory that must not be used in this way",
        "허용되지 않은 방식으로 메모리를 사용했습니다",
    ),
    ("memory that is not there", "없는 메모리를 사용했습니다"),
    (
        "a system call that is not allowed",
        "허용되지 않은 시스템 호출을 했습니다",
    ),
    ("nobody read what it wrote", "읽는 쪽이 없는 곳에 썼습니다"),
    ("someone asked it to end", "다른 쪽에서 종료를 요청했습니다"),
    (
        "someone stopped it to look at it",
        "살펴보려고 잠시 멈춘 상태입니다",
    ),
    ("a signal ended it", "신호를 받아 끝났습니다"),
    (
        "memory that is not there or must not be used in this way",
        "없거나 허용되지 않은 메모리를 사용했습니다",
    ),
    (
        "a file behind the memory could not be read",
        "메모리에 연결된 파일을 읽지 못했습니다",
    ),
    ("a place outside an array", "배열 범위를 벗어났습니다"),
    (
        "a number that does not fit",
        "담을 수 없는 큰 수가 나왔습니다",
    ),
    ("calls that go too deep", "함수 호출이 너무 깊어졌습니다"),
    ("damaged memory of the heap", "힙 메모리가 손상되었습니다"),
    (
        "the program found damage or gave up by itself",
        "프로그램이 손상을 발견했거나 스스로 끝냈습니다",
    ),
    (
        "a check in the program failed",
        "프로그램 안의 검사가 실패했습니다",
    ),
    (
        "a C++ exception that nobody caught",
        "처리하지 않은 C++ 예외입니다",
    ),
    (
        "a .NET exception that nobody caught",
        "처리하지 않은 .NET 예외입니다",
    ),
    (
        "an exception that nobody handled",
        "처리하지 않은 예외입니다",
    ),
    (
        "a calculation without a result, such as a division by zero",
        "0으로 나누기처럼 결과가 없는 계산을 했습니다",
    ),
    (
        "more of the computer than the program may use",
        "프로그램에 허용된 자원보다 많이 사용했습니다",
    ),
    (
        "something that the system protects",
        "시스템이 보호하는 것을 건드렸습니다",
    ),
    ("the system stopped it", "시스템이 강제로 끝냈습니다"),
    (
        "someone took this picture of a running program",
        "실행 중인 프로그램을 그대로 떠 둔 것입니다",
    ),
];

/// The meaning in the language of the reader.
pub fn meaning(english: &str, korean: bool) -> &str {
    KOREAN
        .iter()
        .find(|(known, _)| korean && *known == english)
        .map_or(english, |(_, translated)| translated)
}

pub fn signal(number: i32, code: i32, address: Option<u64>, system: System) -> Reason {
    let apple = matches!(system, System::Macos | System::Ios);
    let (kind, meaning) = match number {
        4 => ("SIGILL", "an instruction that the processor does not know"),
        5 => (
            "SIGTRAP",
            "a stop that the program or its language put there",
        ),
        6 => ("SIGABRT", "the program gave up by itself"),
        8 => (
            "SIGFPE",
            if code == 1 {
                "a division by zero"
            } else {
                "a calculation without a result"
            },
        ),
        9 => (
            "SIGKILL",
            "someone, often the system when memory runs out, stopped it",
        ),
        7 if !apple => ("SIGBUS", "memory that the file behind it does not have"),
        10 if apple => ("SIGBUS", "memory that cannot be used in this way"),
        11 => (
            "SIGSEGV",
            match code {
                2 if !apple => "memory that must not be used in this way",
                _ => "memory that is not there",
            },
        ),
        12 if apple => ("SIGSYS", "a system call that is not allowed"),
        31 if !apple => ("SIGSYS", "a system call that is not allowed"),
        19 if !apple => ("SIGSTOP", "someone stopped it to look at it"),
        13 => ("SIGPIPE", "nobody read what it wrote"),
        15 => ("SIGTERM", "someone asked it to end"),
        _ => ("signal", "a signal ended it"),
    };
    let has_address = matches!(kind, "SIGSEGV" | "SIGBUS" | "SIGILL" | "SIGFPE");
    Reason {
        kind: if kind == "signal" {
            format!("signal {number}")
        } else {
            kind.to_owned()
        },
        meaning: meaning.to_owned(),
        // WHY: code 128 comes from the kernel for an address that no memory can have, and code 0 or less from another program.
        address: address.filter(|_| has_address && code > 0 && code != 128),
        impossible: kind == "SIGSEGV" && code == 128,
        ..Reason::default()
    }
}

pub fn windows(code: u32, details: &[u64], at: u64) -> Reason {
    let (kind, meaning) = match code {
        0xc000_0005 => (
            "ACCESS_VIOLATION",
            "memory that is not there or must not be used in this way",
        ),
        0xc000_0006 => (
            "IN_PAGE_ERROR",
            "a file behind the memory could not be read",
        ),
        0xc000_001d => (
            "ILLEGAL_INSTRUCTION",
            "an instruction that the processor does not know",
        ),
        0xc000_008c => ("ARRAY_BOUNDS_EXCEEDED", "a place outside an array"),
        0xc000_0094 => ("INTEGER_DIVIDE_BY_ZERO", "a division by zero"),
        0xc000_0095 => ("INTEGER_OVERFLOW", "a number that does not fit"),
        0xc000_00fd => ("STACK_OVERFLOW", "calls that go too deep"),
        0xc000_0374 => ("HEAP_CORRUPTION", "damaged memory of the heap"),
        0xc000_0409 => (
            "STACK_BUFFER_OVERRUN",
            "the program found damage or gave up by itself",
        ),
        0xc000_0420 => ("ASSERTION_FAILURE", "a check in the program failed"),
        0x8000_0003 => (
            "BREAKPOINT",
            "a stop that the program or its language put there",
        ),
        0xe06d_7363 => ("CPP_EXCEPTION", "a C++ exception that nobody caught"),
        0xe043_4352 => ("CLR_EXCEPTION", "a .NET exception that nobody caught"),
        _ => ("", NOBODY_HANDLED),
    };
    let touches = matches!(code, 0xc000_0005 | 0xc000_0006);
    Reason {
        kind: if kind.is_empty() {
            format!("exception 0x{code:08x}")
        } else {
            kind.to_owned()
        },
        meaning: meaning.to_owned(),
        address: if touches {
            details.get(1).copied()
        } else {
            Some(at)
        },
        access: details.first().filter(|_| touches).map(|way| match way {
            0 => "read",
            1 => "write",
            _ => "execute",
        }),
        ..Reason::default()
    }
}

pub fn apple(kind: u32, first: u64, address: u64) -> Reason {
    let (name, meaning) = match kind {
        1 => (
            "EXC_BAD_ACCESS",
            "memory that is not there or must not be used in this way",
        ),
        2 => (
            "EXC_BAD_INSTRUCTION",
            "an instruction that the processor does not know",
        ),
        3 => (
            "EXC_ARITHMETIC",
            "a calculation without a result, such as a division by zero",
        ),
        5 => ("EXC_SOFTWARE", "the program gave up by itself"),
        6 => (
            "EXC_BREAKPOINT",
            "a stop that the program or its language put there",
        ),
        10 => ("EXC_CRASH", "the program gave up by itself"),
        11 => (
            "EXC_RESOURCE",
            "more of the computer than the program may use",
        ),
        12 => ("EXC_GUARD", "something that the system protects"),
        _ => ("", NOBODY_HANDLED),
    };
    Reason {
        kind: if name.is_empty() {
            format!("exception {kind}")
        } else {
            name.to_owned()
        },
        meaning: meaning.to_owned(),
        address: (kind == 1 && first != 13).then_some(address),
        impossible: kind == 1 && first == 13,
        ..Reason::default()
    }
}
