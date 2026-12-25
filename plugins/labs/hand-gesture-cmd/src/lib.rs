//! Finds one hand in a second of small camera pictures and tells which of five movements it made.
//!
//! It works from the colour and outline of the hand alone, without a model. Everything it cannot
//! tell for sure is no movement.

mod hand;
mod path;

pub use hand::{hands, Hand};
pub use path::{movement, Movement};

/// One picture: red, green and blue for each pixel, row by row, as the camera sees it.
#[derive(Debug, Clone, Copy)]
pub struct Picture<'a> {
    width: usize,
    height: usize,
    rgb: &'a [u8],
}

impl<'a> Picture<'a> {
    /// Nothing when the bytes do not fill the picture exactly.
    pub fn new(width: usize, height: usize, rgb: &'a [u8]) -> Option<Self> {
        (width > 0 && height > 0 && rgb.len() == width * height * 3).then_some(Self {
            width,
            height,
            rgb,
        })
    }
}

#[cfg(test)]
mod tests;
