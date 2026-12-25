//! Layers on a graphics processor. It gives the same numbers as the main processor, up to rounding.

use std::collections::BTreeMap;
use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, PackError, PackResult};
use small_model::model::Layer;
use small_model::Config;
use wgpu::util::DeviceExt;

const WAIT: Duration = Duration::from_secs(30);
const GROUP: u32 = 64;
/// Most words in one piece of work, so that others get their turn on the processor.
pub const PIECE: usize = 64;

/// What each program of the shader reads and writes, by number of the binding.
const PROGRAMS: [(&str, &[u32]); 8] = [
    ("norm", &[0, 1, 2, 4]),
    ("multiply", &[0, 1, 2, 3, 4]),
    ("turn", &[0, 4]),
    ("score", &[0, 1, 2, 4]),
    ("soften", &[0, 4]),
    ("blend", &[0, 1, 2, 4]),
    ("gate", &[0, 1, 4]),
    ("add", &[0, 1, 4]),
];

#[derive(Debug, Clone, Copy)]
enum Program {
    Norm,
    Multiply,
    Turn,
    Score,
    Soften,
    Blend,
    Gate,
    Add,
}

fn unavailable(reason: impl std::fmt::Display) -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        format!("graphics processor: {reason}"),
    )
}

fn wait_for<T>(future: impl Future<Output = T>) -> PackResult<T> {
    let mut future = pin!(future);
    let mut context = Context::from_waker(Waker::noop());
    let begin = Instant::now();
    while begin.elapsed() < WAIT {
        if let Poll::Ready(value) = future.as_mut().poll(&mut context) {
            return Ok(value);
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    Err(unavailable("it does not answer"))
}

/// One graphics processor.
pub struct Card {
    pub name: String,
    /// Part of the main processor's chip, so that its energy counter sees both.
    pub shared: bool,
    device: wgpu::Device,
    queue: wgpu::Queue,
    programs: Vec<wgpu::ComputePipeline>,
    problem: Arc<Mutex<Option<String>>>,
}

#[derive(Debug, Clone, Copy, Default)]
struct Params {
    count: usize,
    wide_in: usize,
    wide_out: usize,
    start: usize,
    room: usize,
    biased: bool,
}

/// The graphics processors of this computer. One that only the main processor plays counts for
/// tests alone, because it gains nothing.
pub fn cards(played: bool) -> PackResult<Vec<Card>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let found = wait_for(instance.enumerate_adapters(wgpu::Backends::PRIMARY))?;
    let mut cards: Vec<Card> = Vec::new();
    for adapter in found {
        let info = adapter.get_info();
        if (info.device_type == wgpu::DeviceType::Cpu) != played {
            continue;
        }
        // WHY: a processor that does not open is left out, because the main one can do it all.
        if cards.iter().all(|card| card.name != info.name) {
            cards.extend(Card::open(&adapter, &info).ok());
        }
    }
    Ok(cards)
}

impl Card {
    fn open(adapter: &wgpu::Adapter, info: &wgpu::AdapterInfo) -> PackResult<Self> {
        let (device, queue) = wait_for(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_limits: adapter.limits(),
            ..wgpu::DeviceDescriptor::default()
        }))?
        .map_err(unavailable)?;
        let problem = Arc::new(Mutex::new(None));
        let seen = Arc::clone(&problem);
        // WHY: without this, wgpu ends the whole process at the first error.
        device.on_uncaptured_error(Arc::new(move |error| {
            let mut seen = seen.lock().unwrap_or_else(PoisonError::into_inner);
            seen.get_or_insert_with(|| error.to_string());
        }));
        let shader = device.create_shader_module(wgpu::include_wgsl!("layers.wgsl"));
        let programs = PROGRAMS
            .iter()
            .map(|(name, _)| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(name),
                    layout: None,
                    module: &shader,
                    entry_point: Some(name),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    cache: None,
                })
            })
            .collect();
        let card = Self {
            name: info.name.clone(),
            shared: info.device_type != wgpu::DeviceType::DiscreteGpu,
            device,
            queue,
            programs,
            problem,
        };
        card.check()?;
        Ok(card)
    }

    fn check(&self) -> PackResult<()> {
        let mut problem = self.problem.lock().unwrap_or_else(PoisonError::into_inner);
        problem
            .take()
            .map_or(Ok(()), |problem| Err(unavailable(problem)))
    }

    fn empty(&self, numbers: usize) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: numbers as u64 * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    fn write(&self, buffer: &wgpu::Buffer, numbers: &[f32]) {
        let bytes: Vec<u8> = numbers.iter().flat_map(|one| one.to_le_bytes()).collect();
        self.queue.write_buffer(buffer, 0, &bytes);
    }

    fn filled(&self, numbers: &[f32]) -> wgpu::Buffer {
        let buffer = self.empty(numbers.len());
        self.write(&buffer, numbers);
        buffer
    }

    fn encoder(&self) -> wgpu::CommandEncoder {
        self.device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default())
    }

    fn poll(&self) -> PackResult<()> {
        let all = wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(WAIT),
        };
        self.device.poll(all).map_err(unavailable)?;
        self.check()
    }

    fn read(&self, buffer: &wgpu::Buffer, numbers: usize) -> PackResult<Vec<f32>> {
        let bytes = numbers as u64 * 4;
        let readable = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self.encoder();
        encoder.copy_buffer_to_buffer(buffer, 0, &readable, 0, bytes);
        self.queue.submit([encoder.finish()]);
        let (send, receive) = std::sync::mpsc::channel();
        readable.map_async(wgpu::MapMode::Read, .., move |result| {
            drop(send.send(result));
        });
        self.poll()?;
        receive
            .try_recv()
            .map_err(unavailable)?
            .map_err(unavailable)?;
        let view = readable.get_mapped_range(..).map_err(unavailable)?;
        let numbers = view.as_chunks::<4>().0.iter();
        Ok(numbers.map(|one| f32::from_le_bytes(*one)).collect())
    }

    /// Whether the largest matrix fits into one buffer of this processor.
    pub fn takes(&self, config: &Config) -> bool {
        let all = config.heads * config.head;
        let largest = config.width * all.max(config.inner) * 4;
        let limits = self.device.limits();
        largest as u64
            <= limits
                .max_buffer_size
                .min(limits.max_storage_buffer_binding_size)
            && [config.width, config.inner, all]
                .iter()
                .all(|size| size.is_multiple_of(4))
    }
}

struct Held {
    parts: Vec<wgpu::Buffer>,
    biases: Vec<Option<wgpu::Buffer>>,
    norms: [wgpu::Buffer; 2],
    keys: wgpu::Buffer,
    values: wgpu::Buffer,
}

/// Some layers of a model on a processor, with what they remember of the text.
pub struct Desk<'a> {
    card: &'a Card,
    config: Config,
    /// Words that it can remember.
    room: usize,
    held: BTreeMap<usize, Held>,
    x: wgpu::Buffer,
    quiet: wgpu::Buffer,
    query: wgpu::Buffer,
    scores: wgpu::Buffer,
    mixed: wgpu::Buffer,
    out: wgpu::Buffer,
    gate: wgpu::Buffer,
    up: wgpu::Buffer,
    nothing: wgpu::Buffer,
}

impl<'a> Desk<'a> {
    pub fn new(card: &'a Card, config: &Config, room: usize) -> Self {
        let all = config.heads * config.head;
        Self {
            x: card.empty(PIECE * config.width),
            quiet: card.empty(PIECE * config.width),
            query: card.empty(PIECE * all),
            scores: card.empty(PIECE * config.heads * room),
            mixed: card.empty(PIECE * all),
            out: card.empty(PIECE * config.width),
            gate: card.empty(PIECE * config.inner),
            up: card.empty(PIECE * config.inner),
            nothing: card.filled(&[0.0; 4]),
            config: config.clone(),
            held: BTreeMap::new(),
            room,
            card,
        }
    }

    /// Takes a layer. It stays until the desk goes.
    pub fn take(&mut self, at: usize, layer: &Layer) -> PackResult<()> {
        let shared = self.room * self.config.groups * self.config.head;
        let card = self.card;
        let bias = |bias: &Option<Vec<f32>>| bias.as_deref().map(|bias| card.filled(bias));
        let held = Held {
            parts: layer
                .parts
                .iter()
                .map(|part| card.filled(&part.weight.full()))
                .collect(),
            biases: layer.parts.iter().map(|part| bias(&part.bias)).collect(),
            norms: [card.filled(&layer.before), card.filled(&layer.between)],
            keys: card.empty(shared),
            values: card.empty(shared),
        };
        self.held.insert(at, held);
        card.queue.submit([]);
        card.poll()
    }

    pub fn has(&self, at: usize) -> bool {
        self.held.contains_key(&at)
    }

    fn work(
        &self,
        pass: &mut wgpu::ComputePass<'_>,
        program: Program,
        params: Params,
        buffers: [&wgpu::Buffer; 4],
        (wide, high): (usize, usize),
    ) {
        let whole = [
            params.count,
            params.wide_in,
            params.wide_out,
            params.start,
            self.config.heads,
            self.config.groups,
            self.config.head,
            usize::from(params.biased),
        ];
        let mut bytes: Vec<u8> = whole
            .iter()
            .flat_map(|one| (*one as u32).to_le_bytes())
            .collect();
        bytes.extend(self.config.theta.to_le_bytes());
        bytes.extend(self.config.eps.to_le_bytes());
        bytes.extend((params.room as u32).to_le_bytes());
        bytes.extend([0; 4]);
        let device = &self.card.device;
        let numbers = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: None,
            contents: &bytes,
            usage: wgpu::BufferUsages::UNIFORM,
        });
        let [a, b, c, out] = buffers;
        let all = [&numbers, a, b, c, out];
        let pipeline = &self.card.programs[program as usize];
        let entries: Vec<wgpu::BindGroupEntry> = PROGRAMS[program as usize]
            .1
            .iter()
            .map(|binding| wgpu::BindGroupEntry {
                binding: *binding,
                resource: all[*binding as usize].as_entire_binding(),
            })
            .collect();
        let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bindings, &[]);
        pass.dispatch_workgroups((wide as u32).div_ceil(GROUP), high as u32, 1);
    }

    /// Runs layers over at most [`PIECE`] words that stand at `start` and after.
    pub fn run(&self, layers: &[usize], x: &[f32], start: usize) -> PackResult<Vec<f32>> {
        let count = x.len() / self.config.width;
        if count > PIECE || start + count > self.room {
            return Err(PackError::internal("too many words for the processor"));
        }
        self.card.write(&self.x, x);
        for at in layers {
            let held = self.held.get(at);
            let held = held.ok_or_else(|| PackError::internal("the layer is not here"))?;
            let mut encoder = self.card.encoder();
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor::default());
            self.attend(&mut pass, held, start, count);
            self.feed(&mut pass, held, count);
            drop(pass);
            self.card.queue.submit([encoder.finish()]);
        }
        self.card.read(&self.x, x.len())
    }

    fn norm(&self, pass: &mut wgpu::ComputePass<'_>, sizes: &wgpu::Buffer, count: usize) {
        let params = Params {
            count,
            wide_in: self.config.width,
            ..Params::default()
        };
        let buffers = [&self.x, sizes, &self.nothing, &self.quiet];
        // WHY: here a workgroup is a whole row, so the rows go along the first axis.
        self.work(
            pass,
            Program::Norm,
            params,
            buffers,
            (count * GROUP as usize, 1),
        );
    }

    fn multiply(
        &self,
        pass: &mut wgpu::ComputePass<'_>,
        (held, part): (&Held, usize),
        (from, to): (&wgpu::Buffer, &wgpu::Buffer),
        (start, count): (usize, usize),
    ) {
        let Config {
            width,
            inner,
            heads,
            groups,
            head,
            ..
        } = self.config;
        let (wide_in, wide_out) = [
            (width, heads * head),
            (width, groups * head),
            (width, groups * head),
            (heads * head, width),
            (width, inner),
            (width, inner),
            (inner, width),
        ][part];
        let bias = held.biases[part].as_ref();
        let params = Params {
            count,
            wide_in,
            wide_out,
            start,
            biased: bias.is_some(),
            ..Params::default()
        };
        let buffers = [from, &held.parts[part], bias.unwrap_or(&self.nothing), to];
        self.work(pass, Program::Multiply, params, buffers, (wide_out, count));
    }

    fn turn(
        &self,
        pass: &mut wgpu::ComputePass<'_>,
        (buffer, wide_out): (&wgpu::Buffer, usize),
        (start, count): (usize, usize),
        row: usize,
    ) {
        let params = Params {
            count,
            wide_out,
            start,
            room: row,
            ..Params::default()
        };
        let nothing = &self.nothing;
        let buffers = [nothing, nothing, nothing, buffer];
        self.work(pass, Program::Turn, params, buffers, (wide_out / 2, count));
    }

    fn add(&self, pass: &mut wgpu::ComputePass<'_>, count: usize) {
        let params = Params {
            count,
            wide_in: self.config.width,
            ..Params::default()
        };
        let buffers = [&self.out, &self.nothing, &self.nothing, &self.x];
        self.work(
            pass,
            Program::Add,
            params,
            buffers,
            (self.config.width, count),
        );
    }

    fn attend(&self, pass: &mut wgpu::ComputePass<'_>, held: &Held, start: usize, count: usize) {
        let Config {
            heads,
            groups,
            head,
            ..
        } = self.config;
        let nothing = &self.nothing;
        self.norm(pass, &held.norms[0], count);
        self.multiply(pass, (held, 0), (&self.quiet, &self.query), (0, count));
        self.multiply(pass, (held, 1), (&self.quiet, &held.keys), (start, count));
        self.multiply(pass, (held, 2), (&self.quiet, &held.values), (start, count));
        self.turn(pass, (&self.query, heads * head), (start, count), 0);
        self.turn(pass, (&held.keys, groups * head), (start, count), start);
        let params = Params {
            count,
            start,
            room: self.room,
            ..Params::default()
        };
        let (rows, seen) = (count * heads, start + count);
        let buffers = [&self.query, &held.keys, nothing, &self.scores];
        self.work(pass, Program::Score, params, buffers, (seen, rows));
        let buffers = [nothing, nothing, nothing, &self.scores];
        self.work(
            pass,
            Program::Soften,
            params,
            buffers,
            (rows * GROUP as usize, 1),
        );
        let buffers = [&self.scores, &held.values, nothing, &self.mixed];
        self.work(pass, Program::Blend, params, buffers, (heads * head, count));
        self.multiply(pass, (held, 3), (&self.mixed, &self.out), (0, count));
        self.add(pass, count);
    }

    fn feed(&self, pass: &mut wgpu::ComputePass<'_>, held: &Held, count: usize) {
        self.norm(pass, &held.norms[1], count);
        self.multiply(pass, (held, 4), (&self.quiet, &self.gate), (0, count));
        self.multiply(pass, (held, 5), (&self.quiet, &self.up), (0, count));
        let params = Params {
            count,
            wide_in: self.config.inner,
            ..Params::default()
        };
        let buffers = [&self.up, &self.nothing, &self.nothing, &self.gate];
        self.work(
            pass,
            Program::Gate,
            params,
            buffers,
            (self.config.inner, count),
        );
        self.multiply(pass, (held, 6), (&self.gate, &self.out), (0, count));
        self.add(pass, count);
    }

    /// The keys and values of the first words, one row for each word.
    pub fn rows(&self, at: usize, count: usize) -> PackResult<[Vec<f32>; 2]> {
        let held = self.held.get(&at);
        let held = held.ok_or_else(|| PackError::internal("the layer is not here"))?;
        let numbers = count * self.config.groups * self.config.head;
        Ok([
            self.card.read(&held.keys, numbers)?,
            self.card.read(&held.values, numbers)?,
        ])
    }

    /// Takes the keys and values of words that ran elsewhere.
    pub fn fill(&self, at: usize, [keys, values]: &[Vec<f32>; 2]) -> PackResult<()> {
        let held = self.held.get(&at);
        let held = held.ok_or_else(|| PackError::internal("the layer is not here"))?;
        self.card.write(&held.keys, keys);
        self.card.write(&held.values, values);
        Ok(())
    }
}
