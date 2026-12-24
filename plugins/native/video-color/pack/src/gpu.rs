//! Previews on the graphics processor, in pieces that leave room for others.
//!
//! The chat model runs on the same processor, and it cannot interrupt work that has begun. So a
//! picture is cut into bands of rows. Each band is one short submission, the next one starts only
//! when it is done, and its size follows from how long the last ones took.

use std::future::Future;
use std::pin::pin;
use std::sync::{Arc, Mutex, PoisonError};
use std::task::{Context, Poll, Waker};
use std::time::{Duration, Instant};

use lattice_pack_sdk::{ErrorCode, Host, PackError, PackResult};
use wgpu::util::DeviceExt;

use crate::color::Rgb;
use crate::cube::{Cube, Table};
use crate::image::Picture;

/// Longest time that one submission may take.
pub const LIMIT_MS: f64 = 5.0;
const AIM_MS: f64 = 2.0;
const FIRST_ROWS: usize = 8;
const GROUP: u32 = 64;
/// Pixels that are on the processor at a time. The first use of a large buffer costs many
/// milliseconds inside one submission, so whole pictures do not go there at once.
const BAND: usize = 1 << 18;
const WAIT: Duration = Duration::from_secs(10);

/// What the work cost.
#[derive(Debug, Clone, PartialEq)]
pub struct Cost {
    pub adapter: String,
    pub submissions: u32,
    pub longest_ms: f64,
    pub total_ms: f64,
    /// Whether the processor measured the time itself. Otherwise it includes waiting for others.
    pub measured_by_gpu: bool,
}

struct Processor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    adapter: String,
    problem: Arc<Mutex<Option<String>>>,
    clock: Option<Clock>,
}

struct Clock {
    queries: wgpu::QuerySet,
    resolved: wgpu::Buffer,
    readable: wgpu::Buffer,
    /// Nanoseconds per tick.
    period: f64,
}

/// Grades a picture with a baked 3D table. Answers 8-bit RGB.
///
/// `duty_percent` is the largest part of the time that the processor may be busy with it.
pub fn render(
    host: &dyn Host,
    picture: &Picture,
    cube: &Cube,
    duty_percent: u32,
) -> PackResult<(Vec<u8>, Cost)> {
    let Table::Three(size, colors) = &cube.table else {
        return Err(PackError::internal("the preview needs a 3D table"));
    };
    let processor = Processor::open()?;
    let (device, queue) = (&processor.device, &processor.queue);
    let padded = |colors: &[Rgb]| -> Vec<u8> {
        colors
            .iter()
            .flat_map(|color| [color[0], color[1], color[2], 0.0])
            .flat_map(f32::to_le_bytes)
            .collect()
    };
    let empty = |size: u64, usage: wgpu::BufferUsages| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: None,
            size,
            usage,
            mapped_at_creation: false,
        })
    };
    let table = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &padded(colors),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let band = BAND.max(picture.width);
    let source = empty(
        band as u64 * 16,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
    );
    let result = empty(
        band as u64 * 4,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
    );
    let readable = empty(
        band as u64 * 4,
        wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
    );
    let tile = empty(
        16,
        wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    );
    let shader = device.create_shader_module(wgpu::include_wgsl!("preview.wgsl"));
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: None,
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: wgpu::PipelineCompilationOptions::default(),
        cache: None,
    });
    let buffers = [&tile, &table, &source, &result];
    let entries: Vec<wgpu::BindGroupEntry> = (0..)
        .zip(buffers)
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding,
            resource: buffer.as_entire_binding(),
        })
        .collect();
    let bindings = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &entries,
    });
    processor.check()?;
    let mut cost = Cost {
        adapter: processor.adapter.clone(),
        submissions: 0,
        longest_ms: 0.0,
        total_ms: 0.0,
        measured_by_gpu: processor.clock.is_some(),
    };
    let mut data = Vec::with_capacity(picture.pixels.len() * 3);
    let (mut row, mut rows) = (0, FIRST_ROWS);
    while row < picture.height {
        if host.cancelled() {
            return Err(PackError::new(ErrorCode::Cancelled, "stopped"));
        }
        let now = rows.min(picture.height - row).min(band / picture.width);
        let count = (now * picture.width) as u32;
        let numbers = [count, *size as u32, 0, 0];
        let numbers: Vec<u8> = numbers
            .iter()
            .flat_map(|number| number.to_le_bytes())
            .collect();
        queue.write_buffer(&tile, 0, &numbers);
        let pixels = &picture.pixels[row * picture.width..][..count as usize];
        queue.write_buffer(&source, 0, &padded(pixels));
        let spent = processor.submit(|encoder, timestamps| {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: None,
                timestamp_writes: timestamps,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bindings, &[]);
            pass.dispatch_workgroups(count.div_ceil(GROUP), 1, 1);
            drop(pass);
            encoder.copy_buffer_to_buffer(&result, 0, &readable, 0, u64::from(count) * 4);
        })?;
        let packed = processor.read(&readable, u64::from(count) * 4)?;
        for pixel in packed.as_chunks::<4>().0 {
            data.extend_from_slice(&pixel[..3]);
        }
        cost.add(spent);
        row += now;
        host.progress((row * 900 / picture.height) as u32, "preview");
        let change = (AIM_MS / spent.max(0.01)).clamp(0.25, 2.0);
        rows = ((now as f64 * change) as usize).max(1);
        let rest = 100.0 / f64::from(duty_percent.clamp(1, 100)) - 1.0;
        std::thread::sleep(Duration::from_secs_f64(spent * rest / 1_000.0));
    }
    Ok((data, cost))
}

impl Cost {
    fn add(&mut self, spent: f64) {
        self.submissions += 1;
        self.total_ms += spent;
        self.longest_ms = self.longest_ms.max(spent);
    }
}

fn unavailable(reason: impl std::fmt::Display) -> PackError {
    PackError::new(
        ErrorCode::Unavailable,
        format!("graphics processor: {reason}"),
    )
}

impl Processor {
    fn open() -> PackResult<Self> {
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends: wgpu::Backends::PRIMARY,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = wait_for(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..wgpu::RequestAdapterOptions::default()
        }))?
        .map_err(unavailable)?;
        let info = adapter.get_info();
        if info.device_type == wgpu::DeviceType::Cpu {
            return Err(unavailable("only a software one is here"));
        }
        let timing = adapter.features() & wgpu::Features::TIMESTAMP_QUERY;
        let (device, queue) = wait_for(adapter.request_device(&wgpu::DeviceDescriptor {
            label: None,
            required_features: timing,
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
        let clock = (!timing.is_empty()).then(|| Clock::new(&device, &queue));
        Ok(Self {
            device,
            queue,
            adapter: info.name,
            problem,
            clock,
        })
    }

    fn check(&self) -> PackResult<()> {
        let mut problem = self.problem.lock().unwrap_or_else(PoisonError::into_inner);
        problem
            .take()
            .map_or(Ok(()), |problem| Err(unavailable(problem)))
    }

    /// Runs one piece of work to its end and answers how many milliseconds it took.
    fn submit(
        &self,
        record: impl FnOnce(&mut wgpu::CommandEncoder, Option<wgpu::ComputePassTimestampWrites<'_>>),
    ) -> PackResult<f64> {
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
        record(
            &mut encoder,
            self.clock
                .as_ref()
                .map(|clock| wgpu::ComputePassTimestampWrites {
                    query_set: &clock.queries,
                    beginning_of_pass_write_index: Some(0),
                    end_of_pass_write_index: Some(1),
                }),
        );
        if let Some(clock) = &self.clock {
            encoder.resolve_query_set(&clock.queries, 0..2, &clock.resolved, 0);
            encoder.copy_buffer_to_buffer(&clock.resolved, 0, &clock.readable, 0, 16);
        }
        let waited = self.finish(encoder)?;
        let Some(clock) = &self.clock else {
            return Ok(waited);
        };
        let ticks = self.read(&clock.readable, 16)?;
        let [start, end] = ticks.as_chunks::<8>().0 else {
            return Ok(waited);
        };
        let ticks = u64::from_le_bytes(*end).saturating_sub(u64::from_le_bytes(*start));
        let spent = ticks as f64 * clock.period / 1e6;
        Ok(if spent > 0.0 {
            spent.min(waited)
        } else {
            waited
        })
    }

    fn finish(&self, encoder: wgpu::CommandEncoder) -> PackResult<f64> {
        let begin = Instant::now();
        let index = self.queue.submit([encoder.finish()]);
        self.wait(index)?;
        self.check()?;
        Ok(begin.elapsed().as_secs_f64() * 1_000.0)
    }

    fn wait(&self, submission_index: Option<wgpu::SubmissionIndex>) -> PackResult<()> {
        self.device
            .poll(wgpu::PollType::Wait {
                submission_index,
                timeout: Some(WAIT),
            })
            .map(|_| ())
            .map_err(unavailable)
    }

    fn read(&self, buffer: &wgpu::Buffer, bytes: u64) -> PackResult<Vec<u8>> {
        let (send, receive) = std::sync::mpsc::channel();
        buffer.map_async(wgpu::MapMode::Read, ..bytes, move |result| {
            drop(send.send(result));
        });
        self.wait(None)?;
        receive
            .try_recv()
            .map_err(unavailable)?
            .map_err(unavailable)?;
        let data = buffer
            .get_mapped_range(..bytes)
            .map_err(unavailable)?
            .to_vec();
        buffer.unmap();
        Ok(data)
    }
}

impl Clock {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue) -> Self {
        let buffer = |usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: None,
                size: 16,
                usage,
                mapped_at_creation: false,
            })
        };
        Self {
            queries: device.create_query_set(&wgpu::QuerySetDescriptor {
                label: None,
                ty: wgpu::QueryType::Timestamp,
                count: 2,
            }),
            resolved: buffer(wgpu::BufferUsages::QUERY_RESOLVE | wgpu::BufferUsages::COPY_SRC),
            readable: buffer(wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST),
            period: f64::from(queue.get_timestamp_period()),
        }
    }
}

/// Waits for one of the short futures that open the processor.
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
