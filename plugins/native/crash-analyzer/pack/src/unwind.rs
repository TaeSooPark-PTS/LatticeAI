//! Walks up a stack: with the unwind tables of the programs, then by frame pointers, then by
//! looking for ways back that stand right after a call.

use framehop::aarch64::{CacheAarch64, UnwindRegsAarch64, UnwinderAarch64};
use framehop::x86_64::{CacheX86_64, UnwindRegsX86_64, UnwinderX86_64};
use framehop::FrameAddress;

use crate::model::{Processor, Report, Thread};
use crate::symbols::SymbolFile;

const MOST_FRAMES: usize = 256;
const MOST_GUESSES: usize = 24;
/// Bytes of the stack in which the next way back is looked for.
const SCANNED: u64 = 64 * 1024;

/// How sure it is that the frame was there.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trust {
    Register,
    Table,
    FramePointer,
    Scan,
    /// Looks like a way back, but without the program nobody can check it.
    Guess,
    Listed,
}

impl Trust {
    pub fn name(self) -> &'static str {
        match self {
            Self::Register => "register",
            Self::Table => "unwind_table",
            Self::FramePointer => "frame_pointer",
            Self::Scan => "scan",
            Self::Guess => "guess",
            Self::Listed => "report",
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Step {
    /// Address to look up. For a caller it lies inside the call, not behind it.
    pub address: u64,
    pub trust: Trust,
}

/// Programs that were found for the modules of the report, by the place of the module.
pub struct Programs<'s> {
    pub files: Vec<Vec<&'s SymbolFile>>,
    x64: UnwinderX86_64<Vec<u8>>,
    arm64: UnwinderAarch64<Vec<u8>>,
    known: Vec<bool>,
}

impl<'s> Programs<'s> {
    pub fn new(report: &Report<'_>, files: Vec<Vec<&'s SymbolFile>>) -> Self {
        let mut x64 = UnwinderX86_64::new();
        let mut arm64 = UnwinderAarch64::new();
        let mut known = Vec::new();
        for (module, files) in report.modules.iter().zip(&files) {
            let found = files
                .iter()
                .filter(|file| file.is_program())
                .find_map(|file| file.unwinding(module));
            known.push(found.is_some());
            if let Some(found) = found {
                if report.processor == Processor::Arm64 {
                    arm64.add_module(found);
                } else if report.processor == Processor::X86_64 {
                    x64.add_module(found);
                }
            }
        }
        Self {
            files,
            x64,
            arm64,
            known,
        }
    }

    /// Whether both addresses lie in one function, as far as the symbols tell.
    fn same_function(&self, report: &Report<'_>, one: u64, other: u64) -> bool {
        let place = |address: u64| {
            let at = report.module_at(address)?;
            let inside = address - report.modules.get(at)?.base;
            let start = self
                .files
                .get(at)?
                .iter()
                .find_map(|file| file.function_start(inside))?;
            Some((at, start))
        };
        match (place(one), place(other)) {
            (Some(one), Some(other)) => one == other,
            _ => true,
        }
    }

    /// Whether this can be a way back.
    fn is_way_back(&self, report: &Report<'_>, address: u64) -> WayBack {
        let Some(at) = report.module_at(address) else {
            return WayBack::No;
        };
        let (Some(module), Some(files)) = (report.modules.get(at), self.files.get(at)) else {
            return WayBack::No;
        };
        let inside = address - module.base;
        if inside == 0 {
            return WayBack::No;
        }
        let possible = if let Some(program) = files.iter().find(|file| file.is_program()) {
            if program.follows_call(inside) {
                return WayBack::Yes;
            }
            false
        } else {
            let named = files.first();
            report.memory.may_be_code(address)
                && named.is_none_or(|names| names.is_inside_function(inside))
        };
        if possible {
            WayBack::Perhaps
        } else {
            WayBack::No
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WayBack {
    Yes,
    Perhaps,
    No,
}

#[derive(Clone, Copy)]
struct Now {
    /// Where the program was, or will be when the inner call returns.
    pc: u64,
    sp: u64,
    fp: u64,
    lr: u64,
}

enum Up {
    To(Now),
    End,
}

struct Walk<'a, 'h, 's> {
    report: &'a Report<'h>,
    programs: &'a Programs<'s>,
    word: usize,
    x64_cache: CacheX86_64,
    arm64_cache: CacheAarch64,
}

impl Walk<'_, '_, '_> {
    fn read(&self, address: u64) -> Option<u64> {
        self.report.memory.word(address, self.word)
    }

    /// Nothing when the tables do not help, and `Up::End` where they say that nobody called.
    fn by_table(&mut self, now: Now, first: bool) -> Option<Up> {
        let at = self
            .report
            .module_at(if first { now.pc } else { now.pc - 1 })?;
        if self.programs.known.get(at) != Some(&true) {
            return None;
        }
        let address = if first {
            FrameAddress::from_instruction_pointer(now.pc)
        } else {
            FrameAddress::from_return_address(now.pc)?
        };
        let memory = &self.report.memory;
        let mut read = |address: u64| memory.word(address, 8).ok_or(());
        if self.report.processor == Processor::Arm64 {
            let mut registers = UnwindRegsAarch64::new(now.lr, now.sp, now.fp);
            let next = self
                .programs
                .arm64
                .unwind_frame(address, &mut registers, &mut self.arm64_cache, &mut read)
                .ok()?;
            let Some(next) = next else {
                return Some(Up::End);
            };
            Some(Up::To(Now {
                pc: next.address(),
                sp: registers.sp(),
                fp: registers.fp(),
                lr: registers.lr(),
            }))
        } else {
            let mut registers = UnwindRegsX86_64::new(now.pc, now.sp, now.fp);
            let next = self
                .programs
                .x64
                .unwind_frame(address, &mut registers, &mut self.x64_cache, &mut read)
                .ok()?;
            let Some(next) = next else {
                return Some(Up::End);
            };
            Some(Up::To(Now {
                pc: next.address(),
                sp: registers.sp(),
                fp: registers.bp(),
                lr: 0,
            }))
        }
    }

    /// On arm64 a function that calls nothing keeps the way back in a register only. A function
    /// that has called something finds a place of its own there, or the one that it has saved.
    fn by_link_register(&self, now: Now) -> Option<Now> {
        if self.report.processor != Processor::Arm64
            || self.programs.is_way_back(self.report, now.lr) == WayBack::No
            || self.programs.same_function(self.report, now.pc, now.lr)
            || self.read(now.fp.checked_add(8)?) == Some(now.lr)
        {
            return None;
        }
        Some(Now { pc: now.lr, ..now })
    }

    fn by_frame_pointer(&self, now: Now) -> Option<Now> {
        let word = self.word as u64;
        if now.fp < now.sp || !now.fp.is_multiple_of(word) {
            return None;
        }
        let back = self.read(now.fp.checked_add(word)?)?;
        let fp = self.read(now.fp)?;
        (self.programs.is_way_back(self.report, back) != WayBack::No).then_some(Now {
            pc: back,
            sp: now.fp + word * 2,
            fp,
            lr: back,
        })
    }

    fn by_scan(&self, now: Now) -> Option<(Now, Trust)> {
        let word = self.word as u64;
        let start = now.sp.next_multiple_of(word);
        let end = start.saturating_add(SCANNED);
        let mut at = start;
        while at < end {
            let value = self.read(at)?;
            let trust = match self.programs.is_way_back(self.report, value) {
                WayBack::Yes => Some(Trust::Scan),
                WayBack::Perhaps => Some(Trust::Guess),
                WayBack::No => None,
            };
            if let Some(trust) = trust {
                let before = at.checked_sub(word).and_then(|before| self.read(before));
                let fp = before.filter(|fp| *fp > at && *fp < end).unwrap_or(now.fp);
                let next = Now {
                    pc: value,
                    sp: at + word,
                    fp,
                    lr: value,
                };
                return Some((next, trust));
            }
            at += word;
        }
        None
    }

    /// A call to an address without code has pushed the way back just before.
    fn out_of_nowhere(&self, now: Now) -> Option<Now> {
        if self.report.module_at(now.pc).is_some() {
            return None;
        }
        let word = self.word as u64;
        let (back, sp) = if matches!(self.report.processor, Processor::Arm64 | Processor::Arm) {
            (now.lr, now.sp)
        } else {
            (self.read(now.sp)?, now.sp + word)
        };
        (self.programs.is_way_back(self.report, back) != WayBack::No).then_some(Now {
            pc: back,
            sp,
            ..now
        })
    }
}

/// The frames of a thread, innermost first.
pub fn walk(report: &Report<'_>, programs: &Programs<'_>, thread: &Thread) -> Vec<Step> {
    let roles = report.processor.roles();
    let register = |at: usize| thread.registers.get(roles[at]);
    let (Some(pc), Some(sp)) = (register(0), register(1)) else {
        return Vec::new();
    };
    let mut now = Now {
        pc,
        sp,
        fp: register(2).unwrap_or(0),
        lr: register(3).unwrap_or(0),
    };
    let mut walk = Walk {
        report,
        programs,
        word: report.processor.word(),
        x64_cache: CacheX86_64::new(),
        arm64_cache: CacheAarch64::new(),
    };
    let mut steps = vec![Step {
        address: pc,
        trust: Trust::Register,
    }];
    let mut guesses = 0;
    while steps.len() < MOST_FRAMES {
        let first = steps.len() == 1;
        let jumped = first.then(|| walk.out_of_nowhere(now)).flatten();
        let next = match jumped {
            Some(next) => Some((next, Trust::Scan)),
            None => match walk.by_table(now, first) {
                Some(Up::End) => None,
                Some(Up::To(next)) => Some((next, Trust::Table)),
                None => first
                    .then(|| walk.by_link_register(now))
                    .flatten()
                    .map(|next| (next, Trust::Register))
                    .or_else(|| {
                        let next = walk.by_frame_pointer(now)?;
                        Some((next, Trust::FramePointer))
                    })
                    .or_else(|| walk.by_scan(now)),
            },
        };
        let Some((next, trust)) = next else { break };
        if next.pc < 4_096 || next.sp < now.sp || (next.sp == now.sp && next.pc == now.pc) {
            break;
        }
        guesses += usize::from(trust == Trust::Guess);
        if guesses > MOST_GUESSES {
            break;
        }
        steps.push(Step {
            address: next.pc - 1,
            trust,
        });
        now = next;
    }
    // WHY: behind the last real frame a stack holds old values that only look like more frames.
    while steps.len() > 1
        && steps
            .last()
            .is_some_and(|step| report.module_at(step.address).is_none())
    {
        steps.pop();
    }
    steps
}
