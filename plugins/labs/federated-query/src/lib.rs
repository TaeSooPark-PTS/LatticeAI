//! Numbers about records that another organisation may ask for, without the records themselves.
//!
//! Only totals that the owner described beforehand can be asked for. Every answer gets random noise,
//! sized so that nobody can tell from it whether one person is among the records, and every answer
//! costs a part of a budget. When the budget is spent there are no more answers, because many noisy
//! answers together would say too much.

pub mod budget;
pub mod message;
pub mod noise;
pub mod table;
pub mod total;

/// Privacy loss in thousandths, so that sums stay exact.
pub type Milli = u32;
