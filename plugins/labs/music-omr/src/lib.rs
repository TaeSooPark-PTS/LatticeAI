//! Reads printed music from a picture of a page.

pub mod events;
pub mod net;
pub mod page;
pub mod paper;
pub mod piece;
pub mod score;
pub mod signs;
pub mod staves;
pub mod time;
pub mod xml;

#[cfg(test)]
mod tests;

/// Why a page could not be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    Unreadable(String),
    TooLarge(String),
    NoMusic(String),
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable(why) | Self::TooLarge(why) | Self::NoMusic(why) => f.write_str(why),
        }
    }
}

impl std::error::Error for Problem {}
