//! Matrices as rows one after the other.

/// Numbers from which one row is worth several threads.
const SHARED: usize = 1 << 19;
/// Rows up to which each is worked out on its own. For more, a library that first puts the large
/// matrix in another order is faster.
const FEW: usize = 8;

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

    #[cfg(not(target_os = "macos"))]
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
    if b.turned && !a.turned && (a.rows == 1 || (a.rows <= FEW && b.data.len() >= SHARED)) {
        return few(a, b.data, scale, keep, out);
    }
    whole(a, b, scale, keep, out);
}

/// The matrices of a Mac multiply on a unit of the processor that only its own library reaches.
#[cfg(target_os = "macos")]
mod accelerate {
    use std::ffi::c_int;

    pub const ROWS: c_int = 101;
    pub const PLAIN: c_int = 111;
    pub const TURNED: c_int = 112;

    #[link(name = "Accelerate", kind = "framework")]
    unsafe extern "C" {
        pub fn cblas_sgemm(
            order: c_int,
            turn_a: c_int,
            turn_b: c_int,
            rows: c_int,
            columns: c_int,
            between: c_int,
            scale: f32,
            a: *const f32,
            next_a: c_int,
            b: *const f32,
            next_b: c_int,
            keep: f32,
            out: *mut f32,
            next_out: c_int,
        );
    }
}

#[cfg(target_os = "macos")]
fn whole(a: Matrix, b: Matrix, scale: f32, keep: f32, out: &mut [f32]) {
    let kind = |matrix: &Matrix| match matrix.turned {
        true => (accelerate::TURNED, matrix.rows as i32),
        false => (accelerate::PLAIN, matrix.columns as i32),
    };
    let ((turn_a, next_a), (turn_b, next_b)) = (kind(&a), kind(&b));
    // SAFETY: `multiply` checked the lengths, the sizes of a model fit, and `out` is borrowed alone.
    unsafe {
        accelerate::cblas_sgemm(
            accelerate::ROWS,
            turn_a,
            turn_b,
            a.rows as i32,
            b.columns as i32,
            a.columns as i32,
            scale,
            a.data.as_ptr(),
            next_a.max(1),
            b.data.as_ptr(),
            next_b.max(1),
            keep,
            out.as_mut_ptr(),
            b.columns as i32,
        );
    }
}

#[cfg(not(target_os = "macos"))]
fn whole(a: Matrix, b: Matrix, scale: f32, keep: f32, out: &mut [f32]) {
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

/// A few rows against many. The general way would first put all of `many` in another order, which
/// takes longer than the work itself.
fn few(a: Matrix, many: &[f32], scale: f32, keep: f32, out: &mut [f32]) {
    let wide = a.columns;
    let columns = out.len() / a.rows;
    let threads = match many.len() {
        small if small < SHARED => 1,
        _ => std::thread::available_parallelism().map_or(1, usize::from),
    };
    let part = columns.div_ceil(threads);
    let work = |many: &[f32], mut out: Vec<&mut [f32]>| {
        for (at, other) in many.chunks_exact(wide).enumerate() {
            for (row, out) in a.data.chunks_exact(wide).zip(&mut out) {
                let before = if keep == 0.0 { 0.0 } else { keep * out[at] };
                out[at] = before + scale * dot(row, other);
            }
        }
    };
    let mut parts: Vec<Vec<&mut [f32]>> = Vec::new();
    for row in out.chunks_mut(columns) {
        for (at, piece) in row.chunks_mut(part).enumerate() {
            if parts.len() == at {
                parts.push(Vec::with_capacity(a.rows));
            }
            parts[at].push(piece);
        }
    }
    if threads == 1 {
        for (many, out) in many.chunks(part * wide).zip(parts) {
            work(many, out);
        }
        return;
    }
    std::thread::scope(|scope| {
        for (many, out) in many.chunks(part * wide).zip(parts) {
            scope.spawn(|| work(many, out));
        }
    });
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
    let (left, rest) = a.as_chunks::<16>();
    let (right, others) = b.as_chunks::<16>();
    let mut sums = [0.0; 16];
    for (one, other) in left.iter().zip(right) {
        for at in 0..16 {
            sums[at] += one[at] * other[at];
        }
    }
    let rest = rest.iter().zip(others).map(|(a, b)| a * b);
    sums.iter().sum::<f32>() + rest.sum::<f32>()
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
