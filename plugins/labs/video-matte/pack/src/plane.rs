//! Planes of numbers: one value for each pixel of a picture.

/// Width and height.
pub type Size = (usize, usize);

#[derive(Debug, Clone, PartialEq)]
pub struct Plane {
    pub size: Size,
    pub data: Vec<f32>,
}

impl Plane {
    /// Brightness, from 0 to 255, of a picture with eight bits for red, green and blue.
    pub fn gray(size: Size, rgb: &[u8]) -> Self {
        let data = rgb
            .as_chunks::<3>()
            .0
            .iter()
            .map(|[r, g, b]| 0.299 * f32::from(*r) + 0.587 * f32::from(*g) + 0.114 * f32::from(*b))
            .collect();
        Self { size, data }
    }

    /// Value between the pixels. Outside the picture its border goes on.
    pub fn at(&self, x: f32, y: f32) -> f32 {
        let (width, height) = self.size;
        let x = x.clamp(0.0, (width - 1) as f32);
        let y = y.clamp(0.0, (height - 1) as f32);
        let (left, top) = (x as usize, y as usize);
        let (right, low) = ((left + 1).min(width - 1), (top + 1).min(height - 1));
        let (x, y) = (x - left as f32, y - top as f32);
        let row = |row: usize| {
            let row = row * width;
            self.data[row + left] * (1.0 - x) + self.data[row + right] * x
        };
        row(top) * (1.0 - y) + row(low) * y
    }

    /// Half as large. Each value is the mean of the four it covers.
    pub fn half(&self) -> Self {
        let (width, height) = (self.size.0.div_ceil(2), self.size.1.div_ceil(2));
        let mut data = Vec::with_capacity(width * height);
        for y in 0..height {
            let rows = [2 * y, (2 * y + 1).min(self.size.1 - 1)];
            for x in 0..width {
                let columns = [2 * x, (2 * x + 1).min(self.size.0 - 1)];
                let sum: f32 = rows
                    .iter()
                    .flat_map(|row| columns.iter().map(move |column| (row, column)))
                    .map(|(row, column)| self.data[row * self.size.0 + column])
                    .sum();
                data.push(sum / 4.0);
            }
        }
        Self {
            size: (width, height),
            data,
        }
    }
}

/// Mean over a square of `2 * reach + 1` pixels a side. At the border it covers what there is.
pub fn blurred(data: &[f32], size: Size, reach: usize) -> Vec<f32> {
    let across = means(data, size, reach);
    turned(
        &means(&turned(&across, size), (size.1, size.0), reach),
        (size.1, size.0),
    )
}

fn means(data: &[f32], (width, _): Size, reach: usize) -> Vec<f32> {
    let mut out = Vec::with_capacity(data.len());
    let mut sums = vec![0.0_f64; width + 1];
    for row in data.chunks_exact(width) {
        for (x, value) in row.iter().enumerate() {
            sums[x + 1] = sums[x] + f64::from(*value);
        }
        out.extend((0..width).map(|x| {
            let (from, to) = (x.saturating_sub(reach), (x + reach + 1).min(width));
            ((sums[to] - sums[from]) / (to - from) as f64) as f32
        }));
    }
    out
}

fn turned<T: Copy>(data: &[T], (width, height): Size) -> Vec<T> {
    (0..width)
        .flat_map(|x| (0..height).map(move |y| data[y * width + x]))
        .collect()
}

/// Marks everything within a square around the marked pixels.
pub fn grown(marks: &[bool], size: Size, reach: usize) -> Vec<bool> {
    let across = spread(marks, size.0, reach);
    let turned_size = (size.1, size.0);
    turned(&spread(&turned(&across, size), size.1, reach), turned_size)
}

fn spread(marks: &[bool], width: usize, reach: usize) -> Vec<bool> {
    let mut out = vec![false; marks.len()];
    for (row, out) in marks.chunks_exact(width).zip(out.chunks_exact_mut(width)) {
        let mut until = 0;
        for (x, marked) in row.iter().enumerate() {
            if *marked {
                let end = (x + reach + 1).min(width);
                out[x.saturating_sub(reach).max(until)..end].fill(true);
                until = end;
            }
        }
    }
    out
}

/// What is left when everything unmarked grows.
pub fn shrunk(marks: &[bool], size: Size, reach: usize) -> Vec<bool> {
    let rest: Vec<bool> = marks.iter().map(|marked| !marked).collect();
    grown(&rest, size, reach).iter().map(|gone| !gone).collect()
}

/// How many parts a loop is split into.
pub fn hands() -> usize {
    std::thread::available_parallelism().map_or(1, |count| count.get().min(4))
}
