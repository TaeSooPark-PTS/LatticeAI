//! Formulas of spreadsheets as syntax trees. Nothing here evaluates a formula.

mod lexer;
mod parser;
mod render;

pub use parser::{parse, FormulaError};
pub(super) use render::sheet_name;
pub use render::{column_name, relative_form, render, shifted};

use serde::Serialize;

/// Rows of a sheet in Excel and LibreOffice.
pub const MAX_ROWS: u32 = 1_048_576;
/// Columns of a sheet in Excel and LibreOffice.
pub const MAX_COLS: u32 = 16_384;

/// How a formula is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dialect {
    /// `SUM(Sheet1!A1:B2,3)` as XLSX stores it.
    Excel,
    /// `of:=SUM([Sheet1.A1:.B2];3)` as ODS stores it.
    OpenFormula,
}

/// One row or column number, counted from zero.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Axis {
    pub at: u32,
    pub absolute: bool,
}

/// A corner of an area. A missing axis means the whole row or column.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Corner {
    pub row: Option<Axis>,
    pub col: Option<Axis>,
}

/// A cell or a rectangle of cells, possibly on other sheets or in another workbook.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Reference {
    pub book: Option<String>,
    pub sheet: Option<String>,
    /// Last sheet of a reference through several sheets, such as `Jan:Mar!A1`.
    pub last_sheet: Option<String>,
    pub first: Corner,
    pub last: Corner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Op {
    Add,
    Subtract,
    Multiply,
    Divide,
    Power,
    Concat,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
    Range,
    Intersect,
}

impl Op {
    pub fn is_comparison(self) -> bool {
        matches!(
            self,
            Self::Equal
                | Self::NotEqual
                | Self::Less
                | Self::LessEqual
                | Self::Greater
                | Self::GreaterEqual
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Expr {
    Number {
        value: f64,
        text: String,
    },
    Text(String),
    Bool(bool),
    /// An error written into the formula, such as `#REF!`.
    Error(String),
    /// An argument that was left empty.
    Missing,
    Reference(Reference),
    Name {
        book: Option<String>,
        sheet: Option<String>,
        name: String,
    },
    /// A structured reference: the table name, empty inside the table itself, and its brackets.
    Table {
        table: String,
        selector: String,
    },
    Negate(Box<Expr>),
    Percent(Box<Expr>),
    /// Operators of one precedence level, applied from left to right.
    Chain {
        first: Box<Expr>,
        rest: Vec<(Op, Expr)>,
    },
    Union(Vec<Expr>),
    Call {
        name: String,
        args: Vec<Expr>,
    },
    Array(Vec<Vec<Expr>>),
}

impl Expr {
    /// Visits this expression and everything inside it. `enter` returning `false` skips a subtree.
    pub fn walk<'a>(&'a self, enter: &mut dyn FnMut(&'a Expr) -> bool) {
        if !enter(self) {
            return;
        }
        match self {
            Self::Negate(inner) | Self::Percent(inner) => inner.walk(enter),
            Self::Chain { first, rest } => {
                first.walk(enter);
                for (_, part) in rest {
                    part.walk(enter);
                }
            }
            Self::Union(parts) | Self::Call { args: parts, .. } => {
                for part in parts {
                    part.walk(enter);
                }
            }
            Self::Array(rows) => {
                for part in rows.iter().flatten() {
                    part.walk(enter);
                }
            }
            _ => {}
        }
    }
}
