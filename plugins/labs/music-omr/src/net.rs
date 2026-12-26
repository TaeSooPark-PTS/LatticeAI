//! The small network that finds the signs of music on a straight staff.

use crate::Problem;

/// Numbers of one step of the network for every place of the staff, channel by channel.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    pub wide: usize,
    pub high: usize,
    pub deep: usize,
    pub values: Vec<f32>,
}

impl Sheet {
    fn empty(wide: usize, high: usize, deep: usize) -> Self {
        Self {
            wide,
            high,
            deep,
            values: vec![0.0; wide * high * deep],
        }
    }

    pub fn at(&self, x: usize, y: usize) -> &[f32] {
        let start = (y * self.wide + x) * self.deep;
        &self.values[start..start + self.deep]
    }
}

/// Channels that are worked on at the same time.
const LANES: usize = 8;

/// Weighs all channels of a window, kept as blocks of eight channels that come out.
struct Mix {
    from: usize,
    to: usize,
    weights: Vec<[f32; LANES]>,
    bias: Vec<f32>,
}

impl Mix {
    /// Weights come as `to` rows of `from` numbers.
    fn new(from: usize, to: usize, rows: &[f32], bias: Vec<f32>) -> Self {
        let mut weights = vec![[0.0; LANES]; to.div_ceil(LANES) * from];
        for (out, row) in rows.chunks(from).enumerate() {
            for (index, value) in row.iter().enumerate() {
                weights[(out / LANES) * from + index][out % LANES] = *value;
            }
        }
        Self {
            from,
            to,
            weights,
            bias,
        }
    }

    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn run(&self, input: &[f32], out: &mut [f32], add: bool) {
        for (input, out) in input.chunks(self.from * 4).zip(out.chunks_mut(self.to * 4)) {
            if input.len() == self.from * 4 {
                self.places::<4>(input, out, add);
            } else {
                for (input, out) in input.chunks(self.from).zip(out.chunks_mut(self.to)) {
                    self.places::<1>(input, out, add);
                }
            }
        }
    }

    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn places<const N: usize>(&self, input: &[f32], out: &mut [f32], add: bool) {
        let blocks = self.weights.chunks_exact(self.from);
        for (block, weights) in blocks.enumerate() {
            let mut sums = [[0.0_f32; LANES]; N];
            let mut rows = [&input[..0]; N];
            for (row, values) in rows.iter_mut().zip(input.chunks_exact(self.from)) {
                *row = values;
            }
            for (index, weights) in weights.iter().enumerate() {
                for (sum, row) in sums.iter_mut().zip(&rows) {
                    let value = row[index];
                    for (sum, weight) in sum.iter_mut().zip(weights) {
                        *sum += value * weight;
                    }
                }
            }
            let start = block * LANES;
            let bias = &self.bias[start..(start + LANES).min(self.to)];
            for (sum, out) in sums.iter().zip(out.chunks_exact_mut(self.to)) {
                for ((out, sum), bias) in out[start..].iter_mut().zip(sum).zip(bias) {
                    *out = if add { *out + sum + bias } else { sum + bias };
                }
            }
        }
    }
}

#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn positive(values: &mut [f32]) {
    for value in values {
        *value = value.max(0.0);
    }
}

/// A window over all channels that may move by more than one place.
struct Window {
    size: usize,
    step: usize,
    mix: Mix,
}

impl Window {
    fn run(&self, input: &Sheet) -> Sheet {
        let mut out = Sheet::empty(
            input.wide.div_ceil(self.step),
            input.high.div_ceil(self.step),
            self.mix.to,
        );
        if self.size == 1 {
            self.mix.run(&input.values, &mut out.values, false);
            positive(&mut out.values);
            return out;
        }
        let half = (self.size / 2) as i64;
        let deep = input.deep;
        let line = out.wide * out.deep;
        let wide = out.wide;
        by_rows(
            &mut out.values,
            line,
            wide * self.mix.from,
            |y, row, gathered| {
                gathered.fill(0.0);
                for down in 0..self.size {
                    let from_y = (y * self.step + down) as i64 - half;
                    if from_y < 0 || from_y >= input.high as i64 {
                        continue;
                    }
                    let row = from_y as usize * input.wide * deep;
                    let row = &input.values[row..row + input.wide * deep];
                    for (x, window) in gathered.chunks_exact_mut(self.mix.from).enumerate() {
                        let left = (x * self.step) as i64 - half;
                        let skip = (-left).max(0) as usize;
                        let end = (input.wide as i64 - left).clamp(0, self.size as i64) as usize;
                        if skip < end {
                            let from = (left + skip as i64) as usize * deep;
                            let count = (end - skip) * deep;
                            let to = (down * self.size + skip) * deep;
                            window[to..to + count].copy_from_slice(&row[from..from + count]);
                        }
                    }
                }
                self.mix.run(gathered, row, false);
            },
        );
        positive(&mut out.values);
        out
    }
}

/// Looks around each place in every channel, then weighs the channels, and adds that to what was there.
struct Block {
    /// Distance between the places of the window.
    apart: usize,
    /// Weights of the 25 places, channel by channel.
    around: Vec<f32>,
    bias: Vec<f32>,
    mix: Mix,
}

impl Block {
    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn run(&self, sheet: &mut Sheet) {
        let (wide, high, deep) = (sheet.wide, sheet.high, sheet.deep);
        let border = 2 * self.apart;
        let (full_wide, full_high) = (wide + 2 * border, high + 2 * border);
        let mut framed = vec![0.0; full_wide * full_high * deep];
        for (y, row) in sheet.values.chunks_exact(wide * deep).enumerate() {
            let start = ((y + border) * full_wide + border) * deep;
            framed[start..start + wide * deep].copy_from_slice(row);
        }
        by_rows(
            &mut sheet.values,
            wide * deep,
            wide * deep,
            |y, out, line| {
                for (x, place) in line.chunks_exact_mut(deep).enumerate() {
                    let corner = (y * full_wide + x) * deep;
                    self.look(&framed, corner, full_wide * deep, place);
                }
                self.mix.run(line, out, true);
            },
        );
    }

    #[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
    fn look(&self, framed: &[f32], corner: usize, row: usize, out: &mut [f32]) {
        let deep = out.len();
        let chunks = out.as_chunks_mut::<LANES>().0;
        for (block, out) in chunks.iter_mut().enumerate() {
            let first = block * LANES;
            let mut sums = [0.0_f32; LANES];
            let weights = self.around.chunks_exact(deep * 5).enumerate();
            for (down, weights) in weights {
                let start = corner + down * self.apart * row + first;
                for (right, weights) in weights.chunks_exact(deep).enumerate() {
                    let from = start + right * self.apart * deep;
                    let values = &framed[from..from + LANES];
                    let weights = &weights[first..first + LANES];
                    for ((sum, value), weight) in sums.iter_mut().zip(values).zip(weights) {
                        *sum += value * weight;
                    }
                }
            }
            let bias = &self.bias[first..first + LANES];
            for ((out, sum), bias) in out.iter_mut().zip(sums).zip(bias) {
                *out = (sum + bias).max(0.0);
            }
        }
    }
}

/// Numbers of a step from which it is shared out among the processors.
const SHARED: usize = 1 << 14;

/// Works out the rows of `all`, each `long` numbers, with a scratch row of `scratch` numbers, on
/// all processors when there is enough work for them.
fn by_rows(
    all: &mut [f32],
    long: usize,
    scratch: usize,
    work: impl Fn(usize, &mut [f32], &mut [f32]) + Sync,
) {
    let rows = all.len() / long.max(1);
    let threads = if all.len() < SHARED {
        1
    } else {
        std::thread::available_parallelism().map_or(1, usize::from)
    };
    let part = rows.div_ceil(threads.max(1)).max(1);
    let some = |first: usize, rows: &mut [f32]| {
        let mut own = vec![0.0; scratch];
        for (at, row) in rows.chunks_exact_mut(long).enumerate() {
            work(first + at, row, &mut own);
        }
    };
    if threads == 1 {
        return some(0, all);
    }
    std::thread::scope(|scope| {
        let mut parts = all.chunks_mut(part * long).enumerate();
        let first = parts.next();
        for (at, rows) in parts {
            let some = &some;
            scope.spawn(move || some(at * part, rows));
        }
        if let Some((_, rows)) = first {
            some(0, rows);
        }
    });
}

/// Adds a sheet of half the size to one of full size.
#[cfg_attr(target_arch = "wasm32", target_feature(enable = "simd128"))]
fn enlarge(small: &Sheet, large: &mut Sheet) {
    let deep = large.deep;
    let (wide, small_line) = (large.wide, small.wide * deep);
    for (y, row) in large.values.chunks_exact_mut(wide * deep).enumerate() {
        let from = (y / 2) * small_line;
        let from = &small.values[from..from + small_line];
        for (x, place) in row.chunks_exact_mut(deep).enumerate() {
            let start = (x / 2) * deep;
            for (value, more) in place.iter_mut().zip(&from[start..start + deep]) {
                *value += more;
            }
        }
    }
}

/// Hands out the trained numbers in the order in which they were written.
struct Reader<'a> {
    rest: &'a [u8],
}

impl Reader<'_> {
    fn number(&mut self) -> Result<usize, Problem> {
        let (first, rest) = self
            .rest
            .split_first_chunk::<4>()
            .ok_or_else(|| Problem::Unreadable("the recogniser is damaged".into()))?;
        self.rest = rest;
        Ok(u32::from_le_bytes(*first) as usize)
    }

    fn floats(&mut self, count: usize) -> Result<Vec<f32>, Problem> {
        if self.rest.len() < count * 2 {
            return Err(Problem::Unreadable("the recogniser is damaged".into()));
        }
        let (own, rest) = self.rest.split_at(count * 2);
        self.rest = rest;
        Ok(own
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| half(u16::from_le_bytes(*pair)))
            .collect())
    }

    fn mix(&mut self, from: usize, to: usize) -> Result<Mix, Problem> {
        let rows = self.floats(from * to)?;
        let bias = self.floats(to)?;
        Ok(Mix::new(from, to, &rows, bias))
    }

    fn window(
        &mut self,
        from: usize,
        to: usize,
        size: usize,
        step: usize,
    ) -> Result<Window, Problem> {
        Ok(Window {
            size,
            step,
            mix: self.mix(from * size * size, to)?,
        })
    }

    fn blocks(&mut self, deep: usize, apart: &[usize]) -> Result<Vec<Block>, Problem> {
        apart
            .iter()
            .map(|apart| {
                Ok(Block {
                    apart: *apart,
                    around: self.floats(25 * deep)?,
                    bias: self.floats(deep)?,
                    mix: self.mix(deep, deep)?,
                })
            })
            .collect()
    }
}

fn half(bits: u16) -> f32 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let power = i32::from((bits >> 10) & 0x1f);
    let part = f32::from(bits & 0x3ff);
    if power == 0 {
        sign * part * 2.0_f32.powi(-24)
    } else {
        sign * (1024.0 + part) * 2.0_f32.powi(power - 25)
    }
}

/// The trained network.
pub struct Net {
    /// Signs that it knows, and numbers that it gives for every note head.
    pub signs: usize,
    pub traits: usize,
    stem: Window,
    first: Vec<Block>,
    to_second: Window,
    second: Vec<Block>,
    to_third: Window,
    third: Vec<Block>,
    from_third: Window,
    second_again: Vec<Block>,
    from_second: Window,
    first_again: Vec<Block>,
    neck: Window,
    heat: Mix,
    detail: Mix,
}

static TRAINED: &[u8] = include_bytes!("recogniser.bin");

impl Net {
    pub fn trained() -> Result<Self, Problem> {
        Self::read(TRAINED)
    }

    pub fn read(bytes: &[u8]) -> Result<Self, Problem> {
        let mut reader = Reader { rest: bytes };
        let mut sizes = [0; 6];
        for size in &mut sizes {
            *size = reader.number()?;
        }
        let [a, b, c, n, signs, traits] = sizes;
        if sizes.iter().any(|size| *size == 0 || *size > 1024)
            || [a, b, c].iter().any(|deep| deep % LANES != 0)
        {
            return Err(Problem::Unreadable("the recogniser is damaged".into()));
        }
        let net = Self {
            signs,
            traits,
            stem: reader.window(1, a, 5, 2)?,
            first: reader.blocks(a, &[1, 1])?,
            to_second: reader.window(a, b, 3, 2)?,
            second: reader.blocks(b, &[1, 1])?,
            to_third: reader.window(b, c, 3, 2)?,
            third: reader.blocks(c, &[1, 2, 3, 1])?,
            from_third: reader.window(c, b, 1, 1)?,
            second_again: reader.blocks(b, &[1, 1])?,
            from_second: reader.window(b, a, 1, 1)?,
            first_again: reader.blocks(a, &[1, 1])?,
            neck: reader.window(a, n, 1, 1)?,
            heat: reader.mix(n, signs)?,
            detail: reader.mix(n, traits)?,
        };
        if reader.rest.is_empty() {
            Ok(net)
        } else {
            Err(Problem::Unreadable("the recogniser is damaged".into()))
        }
    }

    /// Looks at a picture whose sides are multiples of eight.
    pub fn look(&self, wide: usize, high: usize, ink: &[f32]) -> Seen {
        let input = Sheet {
            wide,
            high,
            deep: 1,
            values: ink.to_vec(),
        };
        let go = |blocks: &[Block], sheet: &mut Sheet| {
            for block in blocks {
                block.run(sheet);
            }
        };
        let mut one = self.stem.run(&input);
        go(&self.first, &mut one);
        let mut two = self.to_second.run(&one);
        go(&self.second, &mut two);
        let mut three = self.to_third.run(&two);
        go(&self.third, &mut three);
        enlarge(&self.from_third.run(&three), &mut two);
        drop(three);
        go(&self.second_again, &mut two);
        enlarge(&self.from_second.run(&two), &mut one);
        drop(two);
        go(&self.first_again, &mut one);
        let neck = self.neck.run(&one);
        drop(one);
        let mut heat = Sheet::empty(neck.wide, neck.high, self.signs);
        self.heat.run(&neck.values, &mut heat.values, false);
        Seen { neck, heat }
    }

    /// What is known about a note head at a place.
    pub fn details(&self, seen: &Seen, x: usize, y: usize) -> Vec<f32> {
        let mut out = vec![0.0; self.traits];
        self.detail.run(seen.neck.at(x, y), &mut out, false);
        out
    }
}

/// What the network sees at every second place of a picture.
pub struct Seen {
    neck: Sheet,
    /// How likely each sign is, before it is brought between 0 and 1.
    pub heat: Sheet,
}
