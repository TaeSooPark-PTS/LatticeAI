//! Braille cells, and texts made of them.

/// Raised dots of one cell. Dot 1 is the lowest bit, as in Unicode and in HID.
pub type Cell = u8;

/// Reads dots such as `126`. Cells are separated by spaces.
pub fn dots(text: &str) -> impl Iterator<Item = Cell> + '_ {
    text.split(' ').map(|cell| {
        cell.bytes()
            .filter(|dot| (b'1'..=b'8').contains(dot))
            .fold(0, |cell, dot| cell | 1 << (dot - b'1'))
    })
}

/// Cells, and for each one the character of the text it came from.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Braille {
    pub cells: Vec<Cell>,
    pub from: Vec<usize>,
    /// Characters without a sign. They appear as full cells.
    pub unknown: Vec<char>,
}

impl Braille {
    pub fn push(&mut self, pattern: &str, from: usize) {
        for cell in dots(pattern) {
            self.cells.push(cell);
            self.from.push(from);
        }
    }

    pub fn unknown(&mut self, letter: char, from: usize) {
        self.push("123456", from);
        if !self.unknown.contains(&letter) {
            self.unknown.push(letter);
        }
    }

    /// Breaks the text into lines, between words where possible. Gives beginning and end of each.
    pub fn lines(&self, width: usize) -> Vec<(usize, usize)> {
        let width = width.max(1);
        let mut lines = Vec::new();
        let mut start = 0;
        while start < self.cells.len() {
            let most = (start + width).min(self.cells.len());
            let whole = most == self.cells.len() || self.cells[most] == 0;
            let space = self.cells[start..most].iter().rposition(|cell| *cell == 0);
            let end = match space {
                Some(space) if !whole && space > 0 => start + space,
                _ => most,
            };
            lines.push((start, end));
            start = end;
            while self.cells.get(start) == Some(&0) {
                start += 1;
            }
        }
        lines
    }
}

/// Cells as Unicode braille.
pub fn shown(cells: &[Cell]) -> String {
    let sign = |cell: &Cell| char::from_u32(0x2800 + u32::from(*cell)).unwrap_or('⠀');
    cells.iter().map(sign).collect()
}
