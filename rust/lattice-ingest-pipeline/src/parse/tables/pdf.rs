use lopdf::{Document, Object, ObjectId};

use super::super::pdf_cursor::{operand, Matrix, Placement};
use super::super::pdf_grid::{self, Fragment, Line};
use super::TableSink;

const MAX_PAGE_LINES: usize = 20_000;
const THIN: f32 = 3.0;
/// A jump inside one text operator, in thousandths of the font size.
const WIDE_JUMP: f32 = 1_000.0;
/// Largest distance at which a space still belongs to the text before it, in font sizes.
const NEAR: f32 = 0.15;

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
    let shift = Matrix::shift(-left, -bottom);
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

/// Lines and text positions of one page, gathered while its operators are read once.
#[derive(Default)]
pub struct PageGeometry {
    path: Vec<(f32, f32, f32, f32)>,
    boxes: Vec<(f32, f32, f32, f32)>,
    point: (f32, f32),
    start: (f32, f32),
    lines: Vec<Line>,
    overflow: bool,
    fragments: Vec<Fragment>,
}

impl PageGeometry {
    /// Forgets the unpainted path of a form that ended.
    pub fn leave_form(&mut self) {
        self.path.clear();
        self.boxes.clear();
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

    fn paint(&mut self, ctm: Matrix, stroke: bool, fill: bool) {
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

    pub fn operation(&mut self, operator: &str, operands: &[Object], ctm: Matrix) {
        let at = |index| operand(operands, index);
        match operator {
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
            "S" => self.paint(ctm, true, false),
            "s" | "b" | "b*" => {
                if self.point != self.start {
                    self.segment(self.start.0, self.start.1);
                }
                self.paint(ctm, true, operator != "s");
            }
            "B" | "B*" => self.paint(ctm, true, true),
            "f" | "F" | "f*" => self.paint(ctm, false, true),
            "n" => self.paint(ctm, false, false),
            _ => {}
        }
    }

    /// Records text and, when the font's widths are known, how wide it is on the page.
    pub fn show(&mut self, text: &str, operands: &[Object], at: &Placement, width: Option<f32>) {
        let jumps = operands
            .iter()
            .filter_map(|value| value.as_array().ok())
            .flatten()
            .any(|value| value.as_float().is_ok_and(|gap| gap < -WIDE_JUMP));
        if let Some(previous) = self.fragments.last_mut() {
            let follows = previous.end().is_some_and(|end| {
                (at.x - end).abs() <= at.size * NEAR && (at.y - previous.y).abs() <= at.size * NEAR
            });
            if !at.moved || (follows && text.trim().is_empty()) {
                previous.text.push_str(text);
                previous.uncertain |= jumps;
                previous.known_width = previous.known_width.zip(width).map(|(a, b)| a + b);
                return;
            }
        }
        if at.is_finite() {
            self.fragments.push(Fragment {
                x: at.x,
                y: at.y,
                size: at.size,
                text: text.to_string(),
                uncertain: jumps,
                known_width: width,
            });
        }
    }

    pub fn collect(self, page: u32, sink: &mut TableSink) {
        pdf_grid::collect(page, self.lines, self.fragments, self.overflow, sink);
    }
}
