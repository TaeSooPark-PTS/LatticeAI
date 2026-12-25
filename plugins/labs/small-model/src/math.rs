//! Matrices as rows one after the other.

/// `out += a * b`, where each matrix is given as rows, or as columns when it is turned.
#[derive(Clone, Copy)]
pub struct Matrix<'a> {
    pub data: &'a [f32],
    pub rows: usize,
    pub columns: usize,
    pub turned: bool,
}

pub fn rows(data: &[f32], columns: usize) -> Matrix<'_> {
    let rows = data.len() / columns.max(1);
    Matrix {
        data,
        rows,
        columns,
        turned: false,
    }
}

impl Matrix<'_> {
    #[must_use]
    pub fn turned(self) -> Self {
        Self {
            rows: self.columns,
            columns: self.rows,
            turned: !self.turned,
            ..self
        }
    }

    fn strides(&self) -> (isize, isize) {
        if self.turned {
            (1, self.rows as isize)
        } else {
            (self.columns as isize, 1)
        }
    }
}

/// `out = keep * out + scale * a * b`, with `out` as rows.
pub fn multiply(a: Matrix, b: Matrix, scale: f32, keep: f32, out: &mut [f32]) {
    assert_eq!(a.columns, b.rows, "the matrices do not fit");
    assert_eq!(out.len(), a.rows * b.columns, "the result does not fit");
    assert!(a.data.len() == a.rows * a.columns && b.data.len() == b.rows * b.columns);
    if out.is_empty() {
        return;
    }
    let ((down_a, right_a), (down_b, right_b)) = (a.strides(), b.strides());
    let width = b.columns as isize;
    // SAFETY: the lengths were checked above, and `out` is borrowed alone.
    unsafe {
        matrixmultiply::sgemm(
            a.rows,
            a.columns,
            b.columns,
            scale,
            a.data.as_ptr(),
            down_a,
            right_a,
            b.data.as_ptr(),
            down_b,
            right_b,
            keep,
            out.as_mut_ptr(),
            width,
            1,
        );
    }
}

pub fn softmax(row: &mut [f32]) {
    let most = row.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut sum = 0.0;
    for value in row.iter_mut() {
        *value = (*value - most).exp();
        sum += *value;
    }
    row.iter_mut().for_each(|value| *value /= sum);
}

pub fn largest(row: &[f32]) -> usize {
    let best = row.iter().enumerate().max_by(|a, b| a.1.total_cmp(b.1));
    best.map_or(0, |(at, _)| at)
}

pub fn dot(a: &[f32], b: &[f32]) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

pub fn add(out: &mut [f32], other: &[f32], scale: f32) {
    out.iter_mut()
        .zip(other)
        .for_each(|(out, other)| *out += scale * other);
}

/// Turns each pair of a head by its position, or back.
pub struct Rope {
    speeds: Vec<f32>,
}

impl Rope {
    pub fn new(head: usize, theta: f32) -> Self {
        let speed = |at: usize| theta.powf(-((2 * at) as f32) / head as f32);
        Self {
            speeds: (0..head / 2).map(speed).collect(),
        }
    }

    pub fn turn(&self, head: &mut [f32], position: usize, back: bool) {
        let half = self.speeds.len();
        let (left, right) = head.split_at_mut(half);
        for ((one, other), speed) in left.iter_mut().zip(right).zip(&self.speeds) {
            let (sin, cos) = (position as f32 * speed).sin_cos();
            let sin = if back { -sin } else { sin };
            (*one, *other) = (*one * cos - *other * sin, *other * cos + *one * sin);
        }
    }
}

/// Numbers that only depend on the seed (SplitMix64).
#[derive(Debug, Clone)]
pub struct Dice(pub u64);

impl Dice {
    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    /// Between zero and one, without one.
    pub fn part(&mut self) -> f32 {
        (self.draw() >> 40) as f32 / (1_u32 << 24) as f32
    }

    pub fn below(&mut self, most: usize) -> usize {
        (self.draw() % most.max(1) as u64) as usize
    }

    /// From the normal distribution (Box–Muller).
    pub fn normal(&mut self) -> f32 {
        let far = (-2.0 * (1.0 - self.part()).ln()).sqrt();
        far * (std::f32::consts::TAU * self.part()).cos()
    }
}
