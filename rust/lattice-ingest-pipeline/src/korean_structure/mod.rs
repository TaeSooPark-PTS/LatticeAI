//! Hierarchy of Korean statutes, contracts and academic papers.
//!
//! [`StatuteOutline`] turns 편·장·절·관·조·항·호·목 into nodes with exact byte
//! ranges and a citation for each. A clause whose place in the text is not
//! certain is never cited: [`StatuteOutline::resolve`] answers
//! [`Resolution::Unsure`] when a number is repeated, skipped or out of order.
//! [`references`] resolves the clauses a text mentions, [`court_cases`] finds
//! case numbers, and [`footnotes`] and [`bibliography`] read the notes and the
//! reference list of a paper.

mod cases;
mod markers;
mod nodes;
mod notes;
mod outline;
mod path;
mod references;

#[cfg(test)]
mod tests;

pub use cases::{court_cases, CaseCitation, Disposition};
pub use nodes::structure_children;
pub use notes::{bibliography, footnotes, BibliographyEntry, Footnote};
pub use outline::{ClauseNode, OutlineIssue, OutlineIssueKind, Resolution, StatuteOutline};
pub use path::{ClauseKind, ClauseNumber, ClausePath, ClauseScope};
pub use references::{references, ClauseReference};
