//! Writes crash files in the documented formats around the real programs in `files`, with the
//! stacks that those programs leave when they stop in `Order::total`.

use std::fmt::Write as _;

pub const SECRETS: [&str; 6] = [
    "Hunter2-Seoul-9981",
    "minji",
    "김민지",
    "010-2345-6789",
    "abcDEF123456ghiJKL7890",
    "0F2E61D7",
];
pub const PASSWORD: &str = "db_password=Hunter2-Seoul-9981";
pub const PERSON: &str = "김민지 minji.kim@example.co.kr 010-2345-6789";
pub const TOKEN: &str = "Authorization: Bearer abcDEF123456ghiJKL7890";
pub const WINDOWS_BASE: u64 = 0x7ff6_d0a4_0000;
pub const MAC_BASE: u64 = 0x1_04a0_0000;
const LINUX_BASE: u64 = 0x100_0000;
const WINDOWS_CALLER: u64 = 0x7ffd_5a3b_7614;
const MAC_CALLER: u64 = 0x1_8a3b_4158;

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

struct Dump {
    bytes: Vec<u8>,
    streams: Vec<u32>,
}

impl Dump {
    fn new() -> Self {
        Self {
            bytes: vec![0; 256],
            streams: Vec::new(),
        }
    }

    fn put(&mut self, bytes: &[u8]) -> u32 {
        self.bytes.resize(self.bytes.len().next_multiple_of(16), 0);
        let at = self.bytes.len() as u32;
        self.bytes.extend_from_slice(bytes);
        at
    }

    fn text(&mut self, text: &str) -> u32 {
        let units = utf16(text);
        let mut bytes = (units.len() as u32).to_le_bytes().to_vec();
        bytes.extend(units);
        bytes.extend([0, 0]);
        self.put(&bytes)
    }

    fn stream(&mut self, kind: u32, bytes: &[u8]) {
        let at = self.put(bytes);
        self.streams.extend([kind, bytes.len() as u32, at]);
    }

    fn done(mut self) -> Vec<u8> {
        let mut start = b"MDMP\x93\xa7\0\0".to_vec();
        start.extend(numbers(&[self.streams.len() as u32 / 3, 32]));
        start.resize(32, 0);
        start.extend(numbers(&self.streams));
        self.bytes[..start.len()].copy_from_slice(&start);
        self.bytes
    }
}

pub struct Module<'m> {
    pub base: u64,
    pub size: u32,
    pub time: u32,
    pub path: &'m str,
    pub build: Vec<u8>,
}

pub struct Thread<'t> {
    pub id: u32,
    pub name: &'t str,
    pub context: Vec<u8>,
    pub low: u64,
    pub stack: Vec<u8>,
}

pub struct Crash<'c> {
    pub system: u32,
    pub processor: u16,
    pub modules: Vec<Module<'c>>,
    pub threads: Vec<Thread<'c>>,
    pub code: u32,
    pub flags: u32,
    pub details: Vec<u64>,
    pub at: u64,
    pub extra: Vec<(u32, Vec<u8>)>,
}

pub fn minidump(crash: &Crash<'_>) -> Vec<u8> {
    let mut dump = Dump::new();
    let mut about = crash.processor.to_le_bytes().to_vec();
    about.extend([6, 0, 0, 0, 8, 1]);
    about.extend(numbers(&[10, 0, 26_200, crash.system]));
    about.resize(56, 0);
    dump.stream(7, &about);

    let mut records = (crash.modules.len() as u32).to_le_bytes().to_vec();
    for module in &crash.modules {
        let build = dump.put(&module.build);
        let name = dump.text(module.path);
        records.extend(module.base.to_le_bytes());
        records.extend(numbers(&[module.size, 0, module.time, name]));
        records.extend([0; 52]);
        records.extend(numbers(&[module.build.len() as u32, build]));
        records.extend([0; 24]);
    }
    dump.stream(4, &records);

    let count = (crash.threads.len() as u32).to_le_bytes();
    let (mut records, mut memory, mut names) = (count.to_vec(), count.to_vec(), count.to_vec());
    let mut context = [0; 2];
    for thread in crash.threads.iter().rev() {
        let place = dump.put(&thread.context);
        context = [thread.context.len() as u32, place];
        let stack = dump.put(&thread.stack);
        let mut part = thread.low.to_le_bytes().to_vec();
        part.extend(numbers(&[thread.stack.len() as u32, stack]));
        records.extend(numbers(&[thread.id, 0, 0, 0, 0, 0]));
        records.extend(&part);
        records.extend(numbers(&context));
        memory.extend(part);
        names.extend(thread.id.to_le_bytes());
        names.extend(u64::from(dump.text(thread.name)).to_le_bytes());
    }
    dump.stream(3, &records);
    dump.stream(5, &memory);
    dump.stream(24, &names);

    let mut record = numbers(&[crash.threads[0].id, 0, crash.code, crash.flags, 0, 0]);
    record.extend(crash.at.to_le_bytes());
    record.extend(numbers(&[crash.details.len() as u32, 0]));
    for detail in &crash.details {
        record.extend(detail.to_le_bytes());
    }
    record.resize(160, 0);
    record.extend(numbers(&context));
    dump.stream(6, &record);
    for (kind, bytes) in &crash.extra {
        dump.stream(*kind, bytes);
    }
    dump.done()
}

/// A stack that grows down from `top`, with words at distances from it.
fn stack(top: u64, low: u64, words: &[(u64, u64)]) -> Vec<u8> {
    let above = [TOKEN, PERSON, PASSWORD];
    let mut bytes = vec![0; (top - low) as usize];
    for (below, value) in words {
        let at = bytes.len() - *below as usize;
        bytes[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    bytes.extend([0; 40]);
    for text in above {
        bytes.extend(utf16(text));
        bytes.extend([0, 0]);
        bytes.extend(text.as_bytes());
        bytes.push(0);
    }
    bytes.resize(bytes.len().next_multiple_of(16), 0);
    bytes
}

/// `start` calls `report`, which calls `Order::total` with an order without prices.
pub fn windows() -> Crash<'static> {
    let top = 0x9e_4eff_fef8_u64;
    let low = top - 0xf8;
    let words = [
        (0x08, 0),
        (0x60, WINDOWS_BASE + 0x1193),
        (0x68, top - 8),
        (0xb0, WINDOWS_BASE + 0x10fd),
        (0xb8, top - 0x88),
    ];
    let mut bytes = stack(top, low, &words);
    bytes[0xf8..0x100].copy_from_slice(&WINDOWS_CALLER.to_le_bytes());
    let context = |rsp: u64, rbp: u64, rip: u64| {
        let mut context = vec![0; 1_232];
        context[48..52].copy_from_slice(&0x0010_001f_u32.to_le_bytes());
        for (at, value) in [(152, rsp), (160, rbp), (248, rip)] {
            context[at..at + 8].copy_from_slice(&value.to_le_bytes());
        }
        context[232..240].copy_from_slice(b"Hunter2-");
        context
    };
    let mut build = b"RSDS\xd5\x6a\xf8\x38\x39\x8e\xab\xd0LLD PDB.\x01\0\0\0".to_vec();
    build.extend(b"C:\\Users\\minji\\shop\\build\\Shop.pdb\0");
    let mut other = b"RSDS0123456789abcdef\x01\0\0\0".to_vec();
    other.extend(b"kernel32.pdb\0");
    let idle = 0x9e_50ff_ff00_u64;
    Crash {
        system: 2,
        processor: 9,
        modules: vec![
            Module {
                base: WINDOWS_BASE,
                size: 0x4000,
                time: 0x9885_9be9,
                path: "C:\\Users\\minji\\Shop\\Shop.exe",
                build,
            },
            Module {
                base: 0x7ffd_5a3a_0000,
                size: 0xc2000,
                time: 0x5f1b_2c3d,
                path: "C:\\Windows\\System32\\KERNEL32.DLL",
                build: other,
            },
        ],
        threads: vec![
            Thread {
                id: 6_120,
                name: "main",
                context: context(low, top - 0xb8, WINDOWS_BASE + 0x106b),
                low,
                stack: bytes,
            },
            Thread {
                id: 6_188,
                name: "upload minji.kim@example.co.kr",
                context: context(idle, 0, WINDOWS_CALLER),
                low: idle,
                stack: stack(idle, idle, &[]),
            },
        ],
        code: 0xc000_0005,
        flags: 0,
        details: vec![0, 0],
        at: WINDOWS_BASE + 0x106b,
        extra: vec![(10, utf16(TOKEN)), (0xffff, PASSWORD.into())],
    }
}

/// Registers x0 to x30, sp and pc after `start`, `report` and `Order::total`.
fn arm(base: u64, places: [u64; 3], top: u64, caller: u64) -> (Vec<u64>, u64, Vec<u8>) {
    let low = top - 0xc0;
    let words = [
        (0x10, 0),
        (0x08, caller),
        (0x50, top - 0x10),
        (0x48, base + places[2]),
    ];
    let mut registers = vec![0; 33];
    registers[1] = 3;
    registers[19] = u64::from_le_bytes(*b"Hunter2-");
    registers[29] = top - 0x50;
    registers[30] = base + places[1];
    registers[31] = low;
    registers[32] = base + places[0];
    (registers, low, stack(top, low, &words))
}

fn arm_context(registers: &[u64]) -> Vec<u8> {
    let mut context = 0x0040_0007_u32.to_le_bytes().to_vec();
    context.resize(8, 0);
    context.extend(registers.iter().flat_map(|value| value.to_le_bytes()));
    context.resize(912, 0);
    context
}

fn mac_state() -> (Vec<u64>, u64, Vec<u8>) {
    arm(MAC_BASE, [0x548, 0x5bc, 0x644], 0x1_6d2c_3f00, MAC_CALLER)
}

const MAC_BUILD: [u8; 16] = [
    0xe1, 0x47, 0x7f, 0x5a, 0x81, 0x2c, 0x30, 0x3b, 0xa6, 0x36, 0x75, 0x79, 0xb9, 0x19, 0x07, 0x5c,
];

pub fn mac() -> Crash<'static> {
    let (registers, low, stack) = mac_state();
    let mut build = b"RSDS".to_vec();
    build.extend([0x5a, 0x7f, 0x47, 0xe1, 0x2c, 0x81, 0x3b, 0x30]);
    build.extend(&MAC_BUILD[8..]);
    build.extend(b"\0\0\0\0Shop\0");
    Crash {
        system: 0x8101,
        processor: 12,
        modules: vec![Module {
            base: MAC_BASE,
            size: 0x1788,
            time: 0,
            path: "/Users/minji/Applications/Shop.app/Contents/MacOS/Shop",
            build,
        }],
        threads: vec![Thread {
            id: 77_120,
            name: "main",
            context: arm_context(&registers),
            low,
            stack,
        }],
        code: 1,
        flags: 1,
        details: vec![1, 0],
        at: 0,
        extra: Vec::new(),
    }
}

/// As Breakpad and Crashpad write it on Linux, with their copies of files about the process.
pub fn linux() -> Crash<'static> {
    let places = [66_328, 66_444, 66_580];
    let (registers, low, stack) = arm(LINUX_BASE, places, 0x55_0080_0000, 0);
    let mut build = b"LEpB".to_vec();
    build.extend([
        0xb1, 0x5e, 0x58, 0xc1, 0xec, 0x1e, 0x45, 0xc6, 0x9c, 0xaa, 0x40, 0x5e, 0x69, 0x03, 0xe8,
        0x45, 0x51, 0xd1, 0x18, 0xec,
    ]);
    Crash {
        system: 0x8201,
        processor: 12,
        modules: vec![Module {
            base: LINUX_BASE,
            size: 0x11000,
            time: 0,
            path: "/home/minji/shop/build/order-arm64",
            build,
        }],
        threads: vec![Thread {
            id: 9_416,
            name: "order-arm64",
            context: arm_context(&registers),
            low,
            stack,
        }],
        code: 11,
        flags: 1,
        details: Vec::new(),
        at: 0,
        extra: vec![
            (
                0x4767_0007,
                format!("HOME=/home/minji\0API_KEY=not-a-real-key-7781\0{PASSWORD}\0").into(),
            ),
            (
                0x4767_0006,
                format!("./order-arm64\0--token\0{TOKEN}\0").into(),
            ),
        ],
    }
}

const MAC_UUID: &str = "E1477F5A-812C-303B-A636-7579B919075C";

pub fn ips() -> String {
    let (registers, _, _) = mac_state();
    let state: Vec<_> = registers[..29]
        .iter()
        .map(|value| serde_json::json!({ "value": value }))
        .collect();
    let own = |offset: u64| serde_json::json!({"imageOffset": offset, "imageIndex": 0});
    let about = serde_json::json!({
        "app_name": "Shop", "timestamp": "2026-12-24 10:12:07.00 +0900", "app_version": "1.4.0",
        "slice_uuid": MAC_UUID.to_lowercase(), "build_version": "88", "platform": 1,
        "bundleID": "kr.co.example.shop", "share_with_app_devs": 0, "is_first_party": 0,
        "bug_type": "309", "os_version": "macOS 26.2 (25C56)", "roots_installed": 0,
        "name": "Shop", "incident_id": "5B0C1C80-52BB-4B1F-9C3A-0D5F2E1F7A11"
    });
    let body = serde_json::json!({
        "uptime": 91_000, "procRole": "Foreground", "version": 2, "userID": 501,
        "deployVersion": 210, "modelCode": "Mac16,8", "coalitionID": 1_290,
        "osVersion": {"train": "macOS 26.2", "build": "25C56", "releaseType": "User"},
        "captureTime": "2026-12-24 10:12:06.7712 +0900", "pid": 4_242, "translated": false,
        "cpuType": "ARM-64", "procName": "Shop",
        "procPath": "/Users/minji/Applications/Shop.app/Contents/MacOS/Shop",
        "bundleInfo": {"CFBundleShortVersionString": "1.4.0", "CFBundleVersion": "88",
                       "CFBundleIdentifier": "kr.co.example.shop"},
        "parentProc": "launchd", "parentPid": 1, "responsiblePid": 4_242,
        "crashReporterKey": "0F2E61D7-22AA-7C11-90B1-5D3E8A4C6B70",
        "exception": {"codes": "0x0000000000000001, 0x0000000000000000", "rawCodes": [1, 0],
                      "type": "EXC_BAD_ACCESS", "signal": "SIGSEGV",
                      "subtype": "KERN_INVALID_ADDRESS at 0x0000000000000000"},
        "termination": {"flags": 0, "code": 11, "namespace": "SIGNAL",
                        "indicator": "Segmentation fault: 11", "byProc": "exc handler",
                        "byPid": 4_242},
        "vmRegionInfo": "0 is not in any region.",
        "asi": {"Shop": [format!("order of {PERSON} failed, {PASSWORD}")]},
        "faultingThread": 0,
        "threads": [
            {"triggered": true, "id": 77_120, "queue": "com.apple.main-thread",
             "threadState": {"x": state, "flavor": "ARM_THREAD_STATE64",
                             "lr": {"value": registers[30]}, "fp": {"value": registers[29]},
                             "sp": {"value": registers[31]}, "pc": {"value": registers[32]}},
             "frames": [own(0x548), own(0x5bc), own(0x644),
                        {"imageOffset": 16_728, "symbol": "start", "symbolLocation": 7_184,
                         "imageIndex": 1}]},
            {"id": 77_131, "name": "upload minji.kim@example.co.kr",
             "frames": [{"imageOffset": 16_480, "symbol": "__psynch_cvwait",
                         "symbolLocation": 8, "imageIndex": 1}]}
        ],
        "usedImages": [
            {"source": "P", "arch": "arm64", "base": MAC_BASE, "size": 0x1788,
             "uuid": MAC_UUID.to_lowercase(), "name": "Shop",
             "path": "/Users/minji/Applications/Shop.app/Contents/MacOS/Shop"},
            {"source": "P", "arch": "arm64e", "base": 0x1_8a3b_0000_u64, "size": 647_168,
             "uuid": "3247e185-ced2-36ff-9e29-47a77c23e004", "name": "dyld",
             "path": "/usr/lib/dyld"}
        ],
        "vmSummary": "ReadOnly portion of Libraries: Total=1.6G"
    });
    format!("{about}\n{body:#}\n")
}

pub fn crash() -> String {
    let (registers, _, _) = mac_state();
    let mut text = format!(
        "Process:               Shop [4242]
Path:                  /Users/minji/Applications/Shop.app/Contents/MacOS/Shop
Identifier:            kr.co.example.shop
Version:               1.4.0 (88)
Code Type:             ARM-64 (Native)
Parent Process:        launchd [1]
User ID:               501

Date/Time:             2026-12-24 10:12:06.7712 +0900
OS Version:            macOS 11.7.10 (20G1427)
Report Version:        12
Anonymous UUID:        0F2E61D7-22AA-7C11-90B1-5D3E8A4C6B70

Crashed Thread:        0  Dispatch queue: com.apple.main-thread

Exception Type:        EXC_BAD_ACCESS (SIGSEGV)
Exception Codes:       KERN_INVALID_ADDRESS at 0x0000000000000000
Exception Note:        EXC_CORPSE_NOTIFY

Application Specific Information:
order of {PERSON} failed, {PASSWORD}

Thread 0 Crashed:: Dispatch queue: com.apple.main-thread
"
    );
    for (number, offset) in [0x548, 0x5bc, 0x644].iter().enumerate() {
        let address = MAC_BASE + offset;
        let _ = writeln!(
            text,
            "{number:<4}kr.co.example.shop            \t{address:#018x} {MAC_BASE:#x} + {offset}"
        );
    }
    let _ = write!(
        text,
        "3   dyld                          \t{MAC_CALLER:#018x} start + 7184

Thread 1:: upload minji.kim@example.co.kr
0   dyld                          \t0x000000018a3b4060 __psynch_cvwait + 8

Thread 0 crashed with ARM Thread State (64-bit):
   x0: {:#018x}  x19: {:#018x}   fp: {:#018x}   lr: {:#018x}

Binary Images:
       {MAC_BASE:#x} -        {:#x} +kr.co.example.shop (1.4.0 - 88) <{MAC_UUID}> /Users/minji/Applications/Shop.app/Contents/MacOS/Shop
       0x18a3b0000 -        0x18a44dfff  dyld (852.2) <3247E185-CED2-36FF-9E29-47A77C23E004> /usr/lib/dyld
",
        registers[0],
        registers[19],
        registers[29],
        registers[30],
        MAC_BASE + 0x1787,
    );
    text
}
