use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use lattice_base::store::sealed::connect;
use lattice_base::store::CoreError;
use rusqlite::{params, OpenFlags, OptionalExtension, TransactionBehavior};
use serde_json::{json, Value};

fn env_int(name: &str, default: i64) -> i64 {
    match std::env::var(name) {
        Ok(raw) => raw
            .trim()
            .parse::<i64>()
            .map(|value| value.max(0))
            .unwrap_or(default),
        Err(_) => default,
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TokenBudget {
    pub max_tokens_per_turn: i64,
    pub max_tokens_per_session: i64,
    pub session_used: i64,
}

impl Default for TokenBudget {
    fn default() -> Self {
        Self {
            max_tokens_per_turn: env_int("LATTICEAI_CLOUD_MAX_TOKENS_PER_TURN", 2500),
            max_tokens_per_session: env_int("LATTICEAI_CLOUD_MAX_TOKENS_PER_SESSION", 50_000),
            session_used: 0,
        }
    }
}

impl TokenBudget {
    pub fn check_turn(&self, estimated_input_tokens: i64) -> Option<String> {
        if estimated_input_tokens > self.max_tokens_per_turn {
            return Some(format!(
                "estimated input tokens {estimated_input_tokens} exceed per-turn limit {}",
                self.max_tokens_per_turn
            ));
        }
        if self.session_used.saturating_add(estimated_input_tokens) > self.max_tokens_per_session {
            return Some(format!(
                "session budget would exceed {} (used={}, turn={estimated_input_tokens})",
                self.max_tokens_per_session, self.session_used
            ));
        }
        None
    }

    pub fn try_reserve(&mut self, estimated_input_tokens: i64) -> Result<i64, String> {
        let estimated = estimated_input_tokens.max(0);
        if let Some(reason) = self.check_turn(estimated) {
            return Err(reason);
        }
        self.session_used = self.session_used.saturating_add(estimated);
        Ok(estimated)
    }

    pub fn settle(&mut self, reserved: i64, actual: i64) {
        let reserved = reserved.max(0);
        let actual = actual.max(0);
        self.session_used = self
            .session_used
            .saturating_sub(reserved)
            .saturating_add(actual);
    }

    pub fn record(&mut self, tokens: i64) {
        self.session_used = self.session_used.saturating_add(tokens.max(0));
    }

    pub fn snapshot(&self) -> Value {
        json!({
            "max_tokens_per_turn": self.max_tokens_per_turn,
            "max_tokens_per_session": self.max_tokens_per_session,
            "session_used": self.session_used,
            "session_remaining": (self.max_tokens_per_session - self.session_used).max(0),
        })
    }
}

pub const MAX_BUDGET_SCOPES: usize = 4_096;

#[derive(Debug, Default)]
struct BudgetStore {
    entries: HashMap<String, (u64, TokenBudget)>,
    clock: u64,
}

impl BudgetStore {
    fn touch_and_get_mut(&mut self, key: &str) -> &mut TokenBudget {
        self.clock = self.clock.saturating_add(1);
        let tick = self.clock;
        if !self.entries.contains_key(key) && self.entries.len() >= MAX_BUDGET_SCOPES {
            if let Some(oldest_key) = self
                .entries
                .iter()
                .min_by_key(|(_, (last_tick, _))| *last_tick)
                .map(|(k, _)| k.clone())
            {
                self.entries.remove(&oldest_key);
            }
        }
        let entry = self
            .entries
            .entry(key.to_string())
            .or_insert_with(|| (tick, TokenBudget::default()));
        entry.0 = tick;
        &mut entry.1
    }
}

fn budgets() -> &'static Mutex<BudgetStore> {
    static BUDGETS: OnceLock<Mutex<BudgetStore>> = OnceLock::new();
    BUDGETS.get_or_init(|| Mutex::new(BudgetStore::default()))
}

pub fn scope_key(user_email: Option<&str>, workspace_id: Option<&str>) -> String {
    format!(
        "{}|{}",
        user_email
            .filter(|value| !value.is_empty())
            .unwrap_or("anon"),
        workspace_id
            .filter(|value| !value.is_empty())
            .unwrap_or("global"),
    )
}

#[derive(Debug, Clone)]
pub struct BudgetLedger {
    path: PathBuf,
}

#[derive(Default)]
struct LedgerRow {
    turn: i64,
    session: i64,
    reserved: i64,
    daily: i64,
    date: String,
}

enum Change {
    Read,
    Reserve(i64),
    Settle { reserved: i64, actual: i64 },
    Record(i64),
    Reset,
}

impl BudgetLedger {
    pub fn open(path: &Path) -> Result<Self, lattice_base::store::CoreError> {
        let connection = lattice_base::store::open_read_write(path)?;
        connection.execute_batch(
            "CREATE TABLE IF NOT EXISTS cloud_budget_ledger (
                scope_key TEXT PRIMARY KEY,
                turn_tokens INTEGER NOT NULL,
                session_tokens INTEGER NOT NULL,
                reserved_tokens INTEGER NOT NULL,
                daily_tokens INTEGER NOT NULL,
                window_date TEXT NOT NULL,
                updated_at TEXT NOT NULL
            )",
        )?;
        Ok(Self {
            path: path.to_owned(),
        })
    }

    pub fn budget_for(&self, key: &str) -> Result<TokenBudget, String> {
        self.apply(key, Change::Read)
            .map_err(|_| "cloud budget ledger unavailable".to_owned())?
            .map(|(budget, _)| budget)
    }

    pub fn try_reserve(&self, key: &str, estimated: i64) -> Result<(TokenBudget, i64), String> {
        self.apply(key, Change::Reserve(estimated))
            .map_err(|_| "cloud budget ledger unavailable".to_owned())?
    }

    pub fn settle(&self, key: &str, reserved: i64, actual: i64) -> Result<TokenBudget, String> {
        self.apply(key, Change::Settle { reserved, actual })
            .map_err(|_| "cloud budget ledger unavailable".to_owned())?
            .map(|(budget, _)| budget)
    }

    fn apply(
        &self,
        key: &str,
        change: Change,
    ) -> Result<Result<(TokenBudget, i64), String>, CoreError> {
        let mut conn = connect(&self.path, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        conn.busy_timeout(std::time::Duration::from_millis(500))?;
        let is_read = matches!(change, Change::Read);
        let tx = conn.transaction_with_behavior(if is_read {
            TransactionBehavior::Deferred
        } else {
            TransactionBehavior::Immediate
        })?;
        let key = normalized_scope(key);
        if matches!(change, Change::Reset) {
            tx.execute(
                "DELETE FROM cloud_budget_ledger WHERE scope_key = ?1",
                [key],
            )?;
            tx.commit()?;
            return Ok(Ok((TokenBudget::default(), 0)));
        }
        let mut row = tx
            .query_row(
                "SELECT turn_tokens, session_tokens, reserved_tokens, daily_tokens, window_date
             FROM cloud_budget_ledger WHERE scope_key = ?1",
                [key],
                |row| {
                    Ok(LedgerRow {
                        turn: row.get(0)?,
                        session: row.get(1)?,
                        reserved: row.get(2)?,
                        daily: row.get(3)?,
                        date: row.get(4)?,
                    })
                },
            )
            .optional()?
            .unwrap_or_default();
        let mut budget = TokenBudget {
            session_used: row.session.saturating_add(row.reserved),
            ..TokenBudget::default()
        };
        if is_read {
            return Ok(Ok((budget, 0)));
        }
        use crate::graph_write::{Clock, SystemClock};
        let now = SystemClock.now_iso();
        let today = lattice_base::zone::Zone::System.day_of(lattice_base::pytime::unix_secs_now());
        if row.date != today {
            row.daily = 0;
        }
        let reserved = match change {
            Change::Reserve(estimate) => {
                let reserved = match budget.try_reserve(estimate) {
                    Ok(reserved) => reserved,
                    Err(error) => return Ok(Err(error)),
                };
                row.turn = reserved;
                row.reserved = row.reserved.saturating_add(reserved);
                reserved
            }
            Change::Settle { reserved, actual } => {
                row.reserved -= reserved.clamp(0, row.reserved.max(0));
                row.turn = actual.max(0);
                row.session = row.session.saturating_add(row.turn);
                row.daily = row.daily.saturating_add(row.turn);
                0
            }
            Change::Record(tokens) => {
                row.turn = tokens.max(0);
                row.session = row.session.saturating_add(row.turn);
                row.daily = row.daily.saturating_add(row.turn);
                0
            }
            Change::Read | Change::Reset => unreachable!(),
        };
        tx.execute(
            "INSERT INTO cloud_budget_ledger (
                scope_key, turn_tokens, session_tokens, reserved_tokens, daily_tokens, window_date, updated_at
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(scope_key) DO UPDATE SET turn_tokens=excluded.turn_tokens,
                session_tokens=excluded.session_tokens, reserved_tokens=excluded.reserved_tokens,
                daily_tokens=excluded.daily_tokens, window_date=excluded.window_date, updated_at=excluded.updated_at",
            params![key, row.turn, row.session, row.reserved, row.daily, today, now],
        )?;
        tx.commit()?;
        budget.session_used = row.session.saturating_add(row.reserved);
        Ok(Ok((budget, reserved)))
    }
}

fn normalized_scope(key: &str) -> &str {
    if key.is_empty() {
        "global"
    } else {
        key
    }
}

fn change_budget(key: &str, change: Change) -> Result<(TokenBudget, i64), String> {
    let key = normalized_scope(key);
    let ledger = BudgetLedger {
        path: lattice_base::paths::graph_db_path(),
    };
    let use_ledger = if ledger.path.is_file() {
        let check = || -> Result<bool, CoreError> {
            let conn = connect(&ledger.path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            conn.busy_timeout(std::time::Duration::from_millis(500))?;
            Ok(conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='cloud_budget_ledger')",
                [], |row| row.get(0),
            )?)
        };
        check().map_err(|_| "cloud budget ledger unavailable".to_owned())?
    } else {
        false
    };
    if use_ledger {
        return ledger
            .apply(key, change)
            .map_err(|_| "cloud budget ledger unavailable".to_owned())?;
    }
    let mut guard = budgets()
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    if matches!(change, Change::Reset) {
        guard.entries.remove(key);
        return Ok((TokenBudget::default(), 0));
    }
    let budget = guard.touch_and_get_mut(key);
    let reserved = match change {
        Change::Read => 0,
        Change::Reserve(estimated) => budget.try_reserve(estimated)?,
        Change::Settle { reserved, actual } => {
            budget.settle(reserved, actual);
            0
        }
        Change::Record(tokens) => {
            budget.record(tokens);
            0
        }
        Change::Reset => unreachable!(),
    };
    Ok((budget.clone(), reserved))
}

fn unavailable_budget() -> TokenBudget {
    TokenBudget {
        session_used: i64::MAX,
        ..TokenBudget::default()
    }
}

pub fn budget_for(key: &str) -> TokenBudget {
    change_budget(key, Change::Read)
        .map(|(budget, _)| budget)
        .unwrap_or_else(|_| unavailable_budget())
}

pub fn try_reserve_budget(
    key: &str,
    estimated_input_tokens: i64,
) -> Result<(TokenBudget, i64), String> {
    change_budget(key, Change::Reserve(estimated_input_tokens))
}

pub fn settle_budget(key: &str, reserved: i64, actual: i64) -> TokenBudget {
    change_budget(key, Change::Settle { reserved, actual })
        .map(|(budget, _)| budget)
        .unwrap_or_else(|_| unavailable_budget())
}

pub fn record_budget(key: &str, tokens: i64) -> TokenBudget {
    change_budget(key, Change::Record(tokens))
        .map(|(budget, _)| budget)
        .unwrap_or_else(|_| unavailable_budget())
}

pub fn reset_budget(key: &str) {
    let _ = change_budget(key, Change::Reset);
}
