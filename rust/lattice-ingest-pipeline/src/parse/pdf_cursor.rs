//! Follows where a page's operators place text.

use lopdf::{Dictionary, Object};

const MAX_SAVED_STATES: usize = 1_024;

/// An affine map `[a b c d e f]` as PDF writes it.
#[derive(Debug, Clone, Copy)]
pub struct Matrix(pub [f32; 6]);

impl Matrix {
    pub const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    pub fn shift(x: f32, y: f32) -> Self {
        Self([1.0, 0.0, 0.0, 1.0, x, y])
    }

    pub fn then(self, next: Self) -> Self {
        let ([a, b, c, d, e, f], [g, h, i, j, k, l]) = (self.0, next.0);
        Self([
            a * g + b * i,
            a * h + b * j,
            c * g + d * i,
            c * h + d * j,
            e * g + f * i + k,
            e * h + f * j + l,
        ])
    }

    pub fn apply(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    pub fn from_operands(operands: &[Object]) -> Option<Self> {
        let mut values = [0.0; 6];
        for (index, value) in values.iter_mut().enumerate() {
            *value = operands
                .get(index)?
                .as_float()
                .ok()
                .filter(|value| value.is_finite())?;
        }
        Some(Self(values))
    }
}

pub fn operand(operands: &[Object], index: usize) -> f32 {
    operands
        .get(index)
        .and_then(|value| value.as_float().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

#[derive(Debug, Clone, Copy)]
struct State {
    ctm: Matrix,
    leading: f32,
    spacing: Spacing,
}

/// The settings that decide how far shown text moves.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Spacing {
    pub font_size: f32,
    pub per_char: f32,
    pub per_space: f32,
    pub stretch: f32,
}

#[derive(Clone, Copy)]
pub struct SavedForm {
    state: State,
    depth: usize,
    dropped: usize,
}

/// Where a piece of text starts on the page and which way it runs.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub size: f32,
    /// Unit vector along the baseline.
    pub direction: (f32, f32),
    /// Whether an operator moved the text since the last piece.
    pub moved: bool,
}

impl Placement {
    /// How far a point lies along the baseline and away from it.
    pub fn along(&self, (x, y): (f32, f32)) -> (f32, f32) {
        let (a, b) = self.direction;
        (x * a + y * b, y * a - x * b)
    }

    pub fn is_finite(&self) -> bool {
        [self.x, self.y, self.size]
            .iter()
            .all(|value| value.is_finite())
    }
}

/// The graphics and text state that text positions depend on.
pub struct TextCursor {
    state: State,
    saved: Vec<State>,
    dropped: usize,
    text: Matrix,
    line: Matrix,
    moved: bool,
}

impl TextCursor {
    pub fn new(frame: Matrix) -> Self {
        Self {
            state: State {
                ctm: frame,
                leading: 0.0,
                spacing: Spacing {
                    font_size: 1.0,
                    per_char: 0.0,
                    per_space: 0.0,
                    stretch: 1.0,
                },
            },
            saved: Vec::new(),
            dropped: 0,
            text: Matrix::IDENTITY,
            line: Matrix::IDENTITY,
            moved: true,
        }
    }

    pub fn ctm(&self) -> Matrix {
        self.state.ctm
    }

    pub fn spacing(&self) -> Spacing {
        self.state.spacing
    }

    pub fn enter_form(&mut self, form: &Dictionary) -> SavedForm {
        let saved = SavedForm {
            state: self.state,
            depth: self.saved.len(),
            dropped: self.dropped,
        };
        let matrix = form
            .get(b"Matrix")
            .ok()
            .and_then(|value| value.as_array().ok())
            .and_then(|values| Matrix::from_operands(values));
        if let Some(matrix) = matrix {
            self.state.ctm = matrix.then(self.state.ctm);
        }
        self.moved = true;
        saved
    }

    pub fn leave_form(&mut self, saved: SavedForm) {
        self.state = saved.state;
        self.saved.truncate(saved.depth);
        self.dropped = saved.dropped;
        self.moved = true;
    }

    fn next_line(&mut self, x: f32, y: f32) {
        self.line = Matrix::shift(x, y).then(self.line);
        self.text = self.line;
        self.moved = true;
    }

    fn set_text(&mut self, matrix: Matrix) {
        self.text = matrix;
        self.line = matrix;
        self.moved = true;
    }

    pub fn operation(&mut self, operator: &str, operands: &[Object]) {
        let at = |index| operand(operands, index);
        match operator {
            "q" if self.saved.len() < MAX_SAVED_STATES => self.saved.push(self.state),
            "q" => self.dropped += 1,
            "Q" if self.dropped > 0 => self.dropped -= 1,
            "Q" => self.state = self.saved.pop().unwrap_or(self.state),
            "cm" => {
                if let Some(matrix) = Matrix::from_operands(operands) {
                    self.state.ctm = matrix.then(self.state.ctm);
                }
            }
            "BT" => self.set_text(Matrix::IDENTITY),
            "Tf" => self.state.spacing.font_size = at(1),
            "Tc" => self.state.spacing.per_char = at(0),
            "Tw" => self.state.spacing.per_space = at(0),
            "Tz" => self.state.spacing.stretch = at(0) / 100.0,
            "TL" => self.state.leading = at(0),
            "Tm" => {
                if let Some(matrix) = Matrix::from_operands(operands) {
                    self.set_text(matrix);
                }
            }
            "Td" => self.next_line(at(0), at(1)),
            "TD" => {
                self.state.leading = -at(1);
                self.next_line(at(0), at(1));
            }
            "\"" => {
                self.state.spacing.per_space = at(0);
                self.state.spacing.per_char = at(1);
                self.next_line(0.0, -self.state.leading);
            }
            "T*" | "'" => self.next_line(0.0, -self.state.leading),
            _ => {}
        }
    }

    /// The place of the next text, after which it counts as not moved.
    pub fn place(&mut self) -> Placement {
        let placed = self.text.then(self.state.ctm);
        let [a, b, c, d, x, y] = placed.0;
        let length = a.hypot(b);
        let direction = if length > 0.0 && length.is_finite() {
            (a / length, b / length)
        } else {
            (1.0, 0.0)
        };
        Placement {
            x,
            y,
            size: self.state.spacing.font_size.abs() * c.hypot(d),
            direction,
            moved: std::mem::take(&mut self.moved),
        }
    }

    /// Moves past shown text and returns where it ended on the page.
    pub fn advance(&mut self, distance: f32) -> (f32, f32) {
        self.text = Matrix::shift(distance, 0.0).then(self.text);
        self.text.then(self.state.ctm).apply(0.0, 0.0)
    }
}
