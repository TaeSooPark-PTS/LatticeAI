use lopdf::{Dictionary, Document, Object, ObjectId};

use super::super::pdf_grid::{self, Fragment, Line};
use super::TableSink;

const MAX_SAVED_STATES: usize = 1_024;
const MAX_PAGE_LINES: usize = 20_000;
const THIN: f32 = 3.0;
/// A jump inside one text operator, in thousandths of the font size.
const WIDE_JUMP: f32 = 1_000.0;

/// An affine map `[a b c d e f]` as PDF writes it.
#[derive(Debug, Clone, Copy)]
pub struct Matrix([f32; 6]);

impl Matrix {
    const IDENTITY: Self = Self([1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);

    fn then(self, next: Self) -> Self {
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

    fn apply(self, x: f32, y: f32) -> (f32, f32) {
        let [a, b, c, d, e, f] = self.0;
        (a * x + c * y + e, b * x + d * y + f)
    }

    fn from_operands(operands: &[Object]) -> Option<Self> {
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

fn operand(operands: &[Object], index: usize) -> f32 {
    operands
        .get(index)
        .and_then(|value| value.as_float().ok())
        .filter(|value| value.is_finite())
        .unwrap_or(0.0)
}

fn page_value<'a>(doc: &'a Document, page: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut node = doc.get_dictionary(page).ok()?;
    for _ in 0..32 {
        if let Ok(value) = node.get(key) {
            return doc.dereference(value).ok().map(|(_, value)| value);
        }
        node = doc
            .get_dictionary(node.get(b"Parent").ok()?.as_reference().ok()?)
            .ok()?;
    }
    None
}

/// Maps page space to the page as displayed, after `MediaBox` and `Rotate`.
pub fn page_frame(doc: &Document, page: ObjectId) -> Matrix {
    let corners: Vec<f32> = page_value(doc, page, b"MediaBox")
        .and_then(|value| value.as_array().ok())
        .into_iter()
        .flatten()
        .filter_map(|value| doc.dereference(value).ok()?.1.as_float().ok())
        .collect();
    let [x0, y0, x1, y1] = corners[..] else {
        return Matrix::IDENTITY;
    };
    let (left, bottom) = (x0.min(x1), y0.min(y1));
    let (width, height) = ((x1 - x0).abs(), (y1 - y0).abs());
    let shift = Matrix([1.0, 0.0, 0.0, 1.0, -left, -bottom]);
    let rotate = page_value(doc, page, b"Rotate")
        .and_then(|value| value.as_i64().ok())
        .unwrap_or(0)
        .rem_euclid(360);
    shift.then(Matrix(match rotate {
        90 => [0.0, -1.0, 1.0, 0.0, 0.0, width],
        180 => [-1.0, 0.0, 0.0, -1.0, width, height],
        270 => [0.0, 1.0, -1.0, 0.0, height, 0.0],
        _ => return shift,
    }))
}

#[derive(Clone, Copy)]
struct State {
    ctm: Matrix,
    font_size: f32,
    leading: f32,
}

#[derive(Clone, Copy)]
pub struct SavedForm {
    state: State,
    depth: usize,
    dropped: usize,
}

/// Lines and text positions of one page, gathered while its operators are read once.
pub struct PageGeometry {
    state: State,
    saved: Vec<State>,
    dropped: usize,
    text: Matrix,
    line: Matrix,
    moved: bool,
    path: Vec<(f32, f32, f32, f32)>,
    boxes: Vec<(f32, f32, f32, f32)>,
    point: (f32, f32),
    start: (f32, f32),
    lines: Vec<Line>,
    overflow: bool,
    fragments: Vec<Fragment>,
}

impl PageGeometry {
    pub fn new(frame: Matrix) -> Self {
        Self {
            state: State {
                ctm: frame,
                font_size: 1.0,
                leading: 0.0,
            },
            saved: Vec::new(),
            dropped: 0,
            text: Matrix::IDENTITY,
            line: Matrix::IDENTITY,
            moved: true,
            path: Vec::new(),
            boxes: Vec::new(),
            point: (0.0, 0.0),
            start: (0.0, 0.0),
            lines: Vec::new(),
            overflow: false,
            fragments: Vec::new(),
        }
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
        saved
    }

    pub fn leave_form(&mut self, saved: SavedForm) {
        self.state = saved.state;
        self.saved.truncate(saved.depth);
        self.dropped = saved.dropped;
        self.moved = true;
        self.path.clear();
        self.boxes.clear();
    }

    fn next_line(&mut self, x: f32, y: f32) {
        self.line = Matrix([1.0, 0.0, 0.0, 1.0, x, y]).then(self.line);
        self.text = self.line;
        self.moved = true;
    }

    fn segment(&mut self, x: f32, y: f32) {
        if self.path.len() < MAX_PAGE_LINES {
            self.path.push((self.point.0, self.point.1, x, y));
        } else {
            self.overflow = true;
        }
        self.point = (x, y);
    }

    fn add_line(&mut self, from: (f32, f32), to: (f32, f32)) {
        if self.lines.len() >= MAX_PAGE_LINES {
            self.overflow = true;
        } else if let Some(line) = Line::between(from, to) {
            self.lines.push(line);
        }
    }

    fn paint(&mut self, stroke: bool, fill: bool) {
        let ctm = self.state.ctm;
        for (x0, y0, x1, y1) in std::mem::take(&mut self.path) {
            if stroke {
                self.add_line(ctm.apply(x0, y0), ctm.apply(x1, y1));
            }
        }
        for (x, y, width, height) in std::mem::take(&mut self.boxes) {
            let first = ctm.apply(x, y);
            let last = ctm.apply(x + width, y + height);
            let size = ((last.0 - first.0).abs(), (last.1 - first.1).abs());
            let middle = ((first.0 + last.0) / 2.0, (first.1 + last.1) / 2.0);
            if size.0 <= THIN && size.1 > THIN && (stroke || fill) {
                self.add_line((middle.0, first.1), (middle.0, last.1));
            } else if size.1 <= THIN && size.0 > THIN && (stroke || fill) {
                self.add_line((first.0, middle.1), (last.0, middle.1));
            } else if stroke {
                self.add_line(first, (last.0, first.1));
                self.add_line((last.0, first.1), last);
                self.add_line(last, (first.0, last.1));
                self.add_line((first.0, last.1), first);
            }
        }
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
            "BT" => {
                self.text = Matrix::IDENTITY;
                self.line = Matrix::IDENTITY;
                self.moved = true;
            }
            "Tf" => self.state.font_size = at(1),
            "TL" => self.state.leading = at(0),
            "Tm" => {
                if let Some(matrix) = Matrix::from_operands(operands) {
                    self.text = matrix;
                    self.line = matrix;
                    self.moved = true;
                }
            }
            "Td" => self.next_line(at(0), at(1)),
            "TD" => {
                self.state.leading = -at(1);
                self.next_line(at(0), at(1));
            }
            "T*" | "'" | "\"" => self.next_line(0.0, -self.state.leading),
            "m" => {
                self.point = (at(0), at(1));
                self.start = self.point;
            }
            "l" => self.segment(at(0), at(1)),
            "c" => self.point = (at(4), at(5)),
            "v" | "y" => self.point = (at(2), at(3)),
            "h" => self.segment(self.start.0, self.start.1),
            "re" if self.boxes.len() < MAX_PAGE_LINES => {
                self.boxes.push((at(0), at(1), at(2), at(3)));
            }
            "re" => self.overflow = true,
            "S" => self.paint(true, false),
            "s" | "b" | "b*" => {
                if self.point != self.start {
                    self.segment(self.start.0, self.start.1);
                }
                self.paint(true, operator != "s");
            }
            "B" | "B*" => self.paint(true, true),
            "f" | "F" | "f*" => self.paint(false, true),
            "n" => self.paint(false, false),
            _ => {}
        }
    }

    pub fn show(&mut self, text: &str, operands: &[Object]) {
        let jumps = operands
            .iter()
            .filter_map(|value| value.as_array().ok())
            .flatten()
            .any(|value| value.as_float().is_ok_and(|gap| gap < -WIDE_JUMP));
        if !self.moved {
            if let Some(previous) = self.fragments.last_mut() {
                previous.text.push_str(text);
                previous.uncertain |= jumps;
                return;
            }
        }
        self.moved = false;
        let placed = self.text.then(self.state.ctm);
        let (x, y) = placed.apply(0.0, 0.0);
        let [_, _, c, d, ..] = placed.0;
        let size = self.state.font_size.abs() * c.hypot(d);
        if [x, y, size].iter().all(|value| value.is_finite()) {
            self.fragments.push(Fragment {
                x,
                y,
                size,
                text: text.to_string(),
                uncertain: jumps,
            });
        }
    }

    pub fn collect(self, page: u32, sink: &mut TableSink) {
        pdf_grid::collect(page, self.lines, self.fragments, self.overflow, sink);
    }
}
