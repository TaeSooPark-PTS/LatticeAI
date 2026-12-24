//! Asks Z3, within hard limits, and believes no solution that was not checked.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use serde::Serialize;
use z3::ast::{Bool, Int, Real};
use z3::{Context, Params, SatResult, Solver, StatisticsValue};

use crate::number::{from_solver, Number};
use crate::problem::{Of, Problem, Sort, Term, Value, Variable};

/// Memory that Z3 may use. The limit of the pack in its manifest is higher.
pub const MEMORY_MIB: u32 = 1_024;
const LOOK: Duration = Duration::from_millis(10);
/// How long Z3 may take to notice that it has to stop.
const GRACE: Duration = Duration::from_secs(2);
const STACK: usize = 256 * 1024 * 1024;

/// How much may be used for one question.
#[derive(Debug, Clone, Copy)]
pub struct Limits {
    pub time: Duration,
    pub memory_mib: u32,
    /// Steps of Z3 for one attempt. The same question needs the same steps on every computer.
    pub steps: Option<u32>,
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Time,
    Memory,
    Steps,
    /// The question is outside of what Z3 can decide.
    Incomplete,
    /// Z3 gave an answer that the check did not confirm.
    NotConfirmed,
}

/// One part of a conflict or a proof.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Named {
    pub of: Of,
    pub name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// Values that fulfil everything. They were checked without Z3.
    Possible(Vec<Value>),
    /// These parts cannot all be fulfilled. A second run on them alone agreed.
    Impossible {
        parts: Vec<Named>,
        /// Without any one of the parts there is no conflict.
        smallest: bool,
    },
    Unknown(Reason),
}

/// One process has one Z3, whose memory limit counts for everything in it.
static ONE: Mutex<()> = Mutex::new(());

fn lock(mutex: &Mutex<()>) -> MutexGuard<'_, ()> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Answers problems one after the other within one time limit.
pub struct Session {
    until: Instant,
    limits: Limits,
    _one: MutexGuard<'static, ()>,
}

impl Session {
    pub fn new(limits: Limits) -> Self {
        let one = lock(&ONE);
        z3::set_global_param("memory_max_size", &limits.memory_mib.to_string());
        Self {
            until: Instant::now() + limits.time,
            limits,
            _one: one,
        }
    }

    /// Answers one problem. It returns in time even if Z3 does not.
    pub fn ask(&self, host: &dyn Host, problem: &Problem) -> PackResult<Answer> {
        let stop = Arc::new(AtomicBool::new(false));
        let (send, receive) = channel();
        let task = Task {
            problem: problem.clone(),
            until: self.until,
            steps: self.limits.steps,
            stop: Arc::clone(&stop),
        };
        std::thread::Builder::new()
            .name("z3".into())
            .stack_size(STACK)
            .spawn(move || drop(send.send(task.run())))
            .map_err(|error| PackError::internal(error.to_string()))?;
        loop {
            match receive.recv_timeout(LOOK) {
                Ok(answer) => {
                    if host.cancelled() {
                        return Err(cancelled());
                    }
                    if answer == Answer::Unknown(Reason::Memory) {
                        end_soon();
                    }
                    return Ok(answer);
                }
                // WHY: Z3 without memory can end its thread before it answers.
                Err(RecvTimeoutError::Disconnected) => {
                    end_soon();
                    return Ok(Answer::Unknown(Reason::Memory));
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
            if host.cancelled() {
                stop.store(true, Ordering::Relaxed);
            }
            if Instant::now() > self.until + GRACE {
                end_soon();
                return Ok(Answer::Unknown(Reason::Time));
            }
        }
    }
}

fn cancelled() -> PackError {
    PackError::new(ErrorCode::Cancelled, "stopped")
}

static SPENT: AtomicBool = AtomicBool::new(false);

/// Whether Z3 ran out of memory or did not stop. Such a process should end after its answer, and
/// the application starts a new one for the next question.
pub fn spent() -> bool {
    SPENT.load(Ordering::Relaxed)
}

fn end_soon() {
    SPENT.store(true, Ordering::Relaxed);
}

struct Task {
    problem: Problem,
    until: Instant,
    steps: Option<u32>,
    stop: Arc<AtomicBool>,
}

enum Raw {
    Possible(Option<Vec<Value>>),
    Impossible(Vec<usize>),
    Unknown(Reason),
}

impl Task {
    fn run(&self) -> Answer {
        let context = Context::thread_local();
        let done = AtomicBool::new(false);
        std::thread::scope(|scope| {
            let handle = context.handle();
            let done = &done;
            scope.spawn(move || {
                while !done.load(Ordering::Relaxed) {
                    if self.over() {
                        handle.interrupt();
                    }
                    std::thread::sleep(LOOK);
                }
            });
            let answer = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.answer()));
            done.store(true, Ordering::Relaxed);
            answer.unwrap_or(Answer::Unknown(Reason::Memory))
        })
    }

    fn over(&self) -> bool {
        self.stop.load(Ordering::Relaxed) || Instant::now() >= self.until
    }

    fn answer(&self) -> Answer {
        let parts = self.problem.parts();
        let all: Vec<usize> = (0..parts.len()).collect();
        let first = match self.attempt(&all, 0) {
            Raw::Unknown(reason) => return Answer::Unknown(reason),
            Raw::Possible(values) => {
                return match values {
                    Some(values) if self.problem.holds(&values) => Answer::Possible(values),
                    _ => Answer::Unknown(Reason::NotConfirmed),
                }
            }
            Raw::Impossible(core) => core,
        };
        let mut core = match self.attempt(&first, 1) {
            Raw::Impossible(core) => core,
            Raw::Possible(_) => return Answer::Unknown(Reason::NotConfirmed),
            Raw::Unknown(reason) => return Answer::Unknown(reason),
        };
        let mut smallest = true;
        let mut place = 0;
        while place < core.len() {
            let mut fewer = core.clone();
            fewer.remove(place);
            match self.attempt(&fewer, 0) {
                Raw::Impossible(_) => core = fewer,
                Raw::Possible(_) => place += 1,
                Raw::Unknown(_) => {
                    smallest = false;
                    place += 1;
                }
            }
        }
        let named = core.iter().map(|place| Named {
            of: parts[*place].of,
            name: parts[*place].name.to_string(),
        });
        Answer::Impossible {
            parts: named.collect(),
            smallest,
        }
    }

    /// One run of Z3 with some of the parts.
    fn attempt(&self, chosen: &[usize], seed: u32) -> Raw {
        if self.over() {
            return Raw::Unknown(Reason::Time);
        }
        let solver = Solver::new();
        let mut params = Params::new();
        params.set_u32("random_seed", seed);
        params.set_u32("threads", 1);
        if let Some(steps) = self.steps {
            params.set_u32("rlimit", steps);
        }
        if solver.set_params(&params).is_err() {
            return Raw::Unknown(Reason::Incomplete);
        }
        let symbols: Vec<Symbol> = self
            .problem
            .variables
            .iter()
            .enumerate()
            .map(|(place, variable)| Symbol::new(place, variable, &solver))
            .collect();
        let parts = self.problem.parts();
        let labels: Vec<Bool> = chosen
            .iter()
            .map(|place| Bool::new_const(format!("part{place}")))
            .collect();
        for (place, label) in chosen.iter().zip(&labels) {
            match bool_of(&parts[*place].term, &symbols) {
                Some(term) => solver.assert_and_track(term, label),
                None => return Raw::Unknown(Reason::Incomplete),
            }
        }
        match solver.check() {
            SatResult::Sat => Raw::Possible(
                solver
                    .get_model()
                    .and_then(|model| symbols.iter().map(|symbol| symbol.value(&model)).collect()),
            ),
            SatResult::Unsat => {
                let core = solver.get_unsat_core();
                Raw::Impossible(
                    chosen
                        .iter()
                        .zip(&labels)
                        .filter(|(_, label)| core.contains(label))
                        .map(|(place, _)| *place)
                        .collect(),
                )
            }
            SatResult::Unknown => {
                let why = solver.get_reason_unknown().unwrap_or_default();
                Raw::Unknown(if why.contains("memory") {
                    Reason::Memory
                } else if self.over() {
                    Reason::Time
                } else if self.steps.is_some_and(|most| steps_of(&solver) >= most) {
                    Reason::Steps
                } else if why.contains("cancel") {
                    // WHY: Z3 only says "canceled" for each limit, so memory is what is left.
                    Reason::Memory
                } else {
                    Reason::Incomplete
                })
            }
        }
    }
}

/// Steps that Z3 has taken in this session.
fn steps_of(solver: &Solver) -> u32 {
    match solver.get_statistics().value("rlimit count") {
        Some(StatisticsValue::UInt(steps)) => steps,
        _ => 0,
    }
}

enum Symbol {
    Bool(Bool),
    Whole(Int),
    Decimal(Real),
}

impl Symbol {
    fn new(place: usize, variable: &Variable, solver: &Solver) -> Self {
        let name = format!("variable{place}");
        match &variable.sort {
            Sort::Bool => Self::Bool(Bool::new_const(name)),
            Sort::Whole => Self::Whole(Int::new_const(name)),
            Sort::Decimal => Self::Decimal(Real::new_const(name)),
            Sort::Choice(options) => {
                let symbol = Int::new_const(name);
                solver.assert(symbol.ge(Int::from_i64(0)));
                solver.assert(symbol.lt(Int::from_i64(options.len() as i64)));
                Self::Whole(symbol)
            }
        }
    }

    fn value(&self, model: &z3::Model) -> Option<Value> {
        match self {
            Self::Bool(symbol) => model.eval(symbol, true)?.as_bool().map(Value::Bool),
            Self::Whole(symbol) => {
                from_solver(&model.eval(symbol, true)?.to_string()).map(Value::Number)
            }
            Self::Decimal(symbol) => {
                from_solver(&model.eval(symbol, true)?.to_string()).map(Value::Number)
            }
        }
    }
}

/// Whole numbers stay whole as long as possible, because Z3 knows more about them.
enum Amount {
    Whole(Int),
    Decimal(Real),
}

impl Amount {
    fn decimal(&self) -> Real {
        match self {
            Self::Whole(whole) => whole.to_real(),
            Self::Decimal(decimal) => decimal.clone(),
        }
    }
}

/// Joins two amounts of the same kind.
fn pair<T>(
    left: &Amount,
    right: &Amount,
    whole: impl FnOnce(&Int, &Int) -> T,
    decimal: impl FnOnce(&Real, &Real) -> T,
) -> T {
    match (left, right) {
        (Amount::Whole(left), Amount::Whole(right)) => whole(left, right),
        _ => decimal(&left.decimal(), &right.decimal()),
    }
}

fn constant(number: &Number) -> Option<Amount> {
    if number.is_integer() {
        return number
            .to_integer()
            .to_string()
            .parse()
            .ok()
            .map(|whole: Int| Amount::Whole(whole))
            .or_else(|| decimal_constant(number));
    }
    decimal_constant(number)
}

fn decimal_constant(number: &Number) -> Option<Amount> {
    Real::from_rational_str(&number.numer().to_string(), &number.denom().to_string())
        .map(Amount::Decimal)
}

fn amount_of(term: &Term, symbols: &[Symbol]) -> Option<Amount> {
    match term {
        Term::Number(number) => constant(number),
        Term::Variable(place) => match symbols.get(*place)? {
            Symbol::Whole(symbol) => Some(Amount::Whole(symbol.clone())),
            Symbol::Decimal(symbol) => Some(Amount::Decimal(symbol.clone())),
            Symbol::Bool(_) => None,
        },
        Term::Sum(terms) => {
            let amounts: Vec<Amount> = terms
                .iter()
                .map(|term| amount_of(term, symbols))
                .collect::<Option<_>>()?;
            let whole: Option<Vec<Int>> = amounts
                .iter()
                .map(|amount| match amount {
                    Amount::Whole(whole) => Some(whole.clone()),
                    Amount::Decimal(_) => None,
                })
                .collect();
            Some(match whole {
                Some(whole) => Amount::Whole(Int::add(&whole)),
                None => {
                    let decimals: Vec<Real> = amounts.iter().map(Amount::decimal).collect();
                    Amount::Decimal(Real::add(&decimals))
                }
            })
        }
        Term::Product(left, right) => {
            let (left, right) = (amount_of(left, symbols)?, amount_of(right, symbols)?);
            Some(pair(
                &left,
                &right,
                |a, b| Amount::Whole(Int::mul(&[a.clone(), b.clone()])),
                |a, b| Amount::Decimal(Real::mul(&[a.clone(), b.clone()])),
            ))
        }
        Term::If(condition, yes, no) => {
            let condition = bool_of(condition, symbols)?;
            let (yes, no) = (amount_of(yes, symbols)?, amount_of(no, symbols)?);
            Some(pair(
                &yes,
                &no,
                |a, b| Amount::Whole(condition.ite(a, b)),
                |a, b| Amount::Decimal(condition.ite(a, b)),
            ))
        }
        _ => None,
    }
}

fn bool_of(term: &Term, symbols: &[Symbol]) -> Option<Bool> {
    let all = |terms: &[Term]| -> Option<Vec<Bool>> {
        terms.iter().map(|term| bool_of(term, symbols)).collect()
    };
    let amounts = |left: &Term, right: &Term| -> Option<(Amount, Amount)> {
        Some((amount_of(left, symbols)?, amount_of(right, symbols)?))
    };
    Some(match term {
        Term::True(truth) => Bool::from_bool(*truth),
        Term::Variable(place) => match symbols.get(*place)? {
            Symbol::Bool(symbol) => symbol.clone(),
            _ => return None,
        },
        Term::Not(term) => bool_of(term, symbols)?.not(),
        Term::And(terms) => Bool::and(&all(terms)?),
        Term::Or(terms) => Bool::or(&all(terms)?),
        Term::Same(left, right) => bool_of(left, symbols)?.iff(bool_of(right, symbols)?),
        Term::Equal(left, right) => {
            let (left, right) = amounts(left, right)?;
            pair(
                &left,
                &right,
                |a, b| a.eq(b.clone()),
                |a, b| a.eq(b.clone()),
            )
        }
        Term::Less(left, right) => {
            let (left, right) = amounts(left, right)?;
            pair(
                &left,
                &right,
                |a, b| a.lt(b.clone()),
                |a, b| a.lt(b.clone()),
            )
        }
        Term::LessEqual(left, right) => {
            let (left, right) = amounts(left, right)?;
            pair(
                &left,
                &right,
                |a, b| a.le(b.clone()),
                |a, b| a.le(b.clone()),
            )
        }
        Term::If(condition, yes, no) => {
            bool_of(condition, symbols)?.ite(&bool_of(yes, symbols)?, &bool_of(no, symbols)?)
        }
        Term::Number(_) | Term::Sum(_) | Term::Product(..) => return None,
    })
}
