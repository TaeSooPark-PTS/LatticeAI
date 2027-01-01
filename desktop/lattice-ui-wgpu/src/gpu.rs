//! Draws the scene with one instance for each node and a depth buffer of its own.

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::Arc;

use iced::wgpu;
use iced::widget::shader::{self, Viewport};
use iced::{Rectangle, Size};

use crate::camera::{focal, Camera};
use crate::scene::Scene;

const DEPTH: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;
/// The size of `Look` in the shader.
const LOOK: u64 = 128;
const NODE: u64 = 20;
const CORNER: u64 = 36;
/// The smallest radius of a node on the screen, in pixels.
const LEAST: f32 = 0.75;
/// How many frames may wait for the GPU.
const AHEAD: u32 = 2;

#[derive(Debug)]
pub(crate) struct Picture {
    pub scene: Arc<Scene>,
    pub camera: Camera,
}

struct Loaded {
    scene: u64,
    nodes: wgpu::Buffer,
    count: u32,
    corners: wgpu::Buffer,
    indices: wgpu::Buffer,
    triangles: u32,
}

pub(crate) struct Pipeline {
    balls: wgpu::RenderPipeline,
    solids: wgpu::RenderPipeline,
    look: wgpu::Buffer,
    group: wgpu::BindGroup,
    linear: bool,
    depth: Option<(Size<u32>, wgpu::TextureView)>,
    loaded: Option<Loaded>,
    at: Rectangle,
    /// Frames that the GPU has not finished.
    waiting: Arc<AtomicU32>,
    used: bool,
}

fn bytes(values: impl IntoIterator<Item = f32>) -> Vec<u8> {
    values.into_iter().flat_map(f32::to_le_bytes).collect()
}

fn buffer(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    usage: wgpu::BufferUsages,
    data: &[u8],
) -> wgpu::Buffer {
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("lattice graph"),
        size: (data.len() as u64).max(4),
        usage: usage | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&buffer, 0, data);
    buffer
}

impl Loaded {
    fn new(device: &wgpu::Device, queue: &wgpu::Queue, scene: &Scene) -> Self {
        let mut nodes = Vec::with_capacity(scene.nodes.len() * NODE as usize);
        for node in &scene.nodes {
            let [x, y, z] = node.position;
            nodes.extend(bytes([x, y, z, node.radius]));
            nodes.extend(node.colour);
            nodes.push(255);
        }
        let corners = scene.model.corners.iter();
        let corners =
            bytes(corners.flat_map(|it| [it.position, it.normal, it.colour].into_iter().flatten()));
        let indices: Vec<u8> = (scene.model.indices.iter())
            .flat_map(|at| at.to_le_bytes())
            .collect();
        Self {
            scene: scene.id,
            nodes: buffer(device, queue, wgpu::BufferUsages::VERTEX, &nodes),
            count: scene.nodes.len() as u32,
            corners: buffer(device, queue, wgpu::BufferUsages::VERTEX, &corners),
            indices: buffer(device, queue, wgpu::BufferUsages::INDEX, &indices),
            triangles: scene.model.indices.len() as u32,
        }
    }
}

impl shader::Pipeline for Pipeline {
    fn new(device: &wgpu::Device, _: &wgpu::Queue, format: wgpu::TextureFormat) -> Self {
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("lattice graph"),
            source: wgpu::ShaderSource::Wgsl(include_str!("graph.wgsl").into()),
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("lattice graph"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: wgpu::BufferSize::new(LOOK),
                },
                count: None,
            }],
        });
        let look = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("lattice graph"),
            size: LOOK,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("lattice graph"),
            layout: &layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: look.as_entire_binding(),
            }],
        });
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("lattice graph"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let pipeline = |vertex, fragment, buffer| {
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some(vertex),
                layout: Some(&layout),
                vertex: wgpu::VertexState {
                    module: &module,
                    entry_point: Some(vertex),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    buffers: &[buffer],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH,
                    depth_write_enabled: true,
                    depth_compare: wgpu::CompareFunction::Less,
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &module,
                    entry_point: Some(fragment),
                    compilation_options: wgpu::PipelineCompilationOptions::default(),
                    targets: &[Some(format.into())],
                }),
                multiview: None,
                cache: None,
            })
        };
        let node = wgpu::vertex_attr_array![0 => Float32x4, 1 => Unorm8x4];
        let corner = wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3];
        let balls = pipeline(
            "ball",
            "ball_colour",
            wgpu::VertexBufferLayout {
                array_stride: NODE,
                step_mode: wgpu::VertexStepMode::Instance,
                attributes: &node,
            },
        );
        let solids = pipeline(
            "solid",
            "solid_colour",
            wgpu::VertexBufferLayout {
                array_stride: CORNER,
                step_mode: wgpu::VertexStepMode::Vertex,
                attributes: &corner,
            },
        );
        Self {
            balls,
            solids,
            look,
            group,
            linear: format.is_srgb(),
            depth: None,
            loaded: None,
            at: Rectangle::default(),
            waiting: Arc::default(),
            used: false,
        }
    }

    /// Gives the memory back after a picture without the graph.
    fn trim(&mut self) {
        if !std::mem::take(&mut self.used) {
            self.loaded = None;
            self.depth = None;
        }
    }
}

impl Pipeline {
    /// Keeps the processor from running ahead. A window that nobody sees is not slowed down by
    /// the screen, and every frame that waits keeps its memory.
    fn keep_pace(&self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.waiting.load(Ordering::Acquire) >= AHEAD {
            // WHY: a device that is lost reports itself where the window is drawn.
            let _ = device.poll(wgpu::PollType::wait_indefinitely());
        }
        self.waiting.fetch_add(1, Ordering::AcqRel);
        let waiting = Arc::clone(&self.waiting);
        queue.on_submitted_work_done(move || {
            waiting.fetch_sub(1, Ordering::AcqRel);
        });
    }

    fn size_depth(&mut self, device: &wgpu::Device, size: Size<u32>) {
        if self.depth.as_ref().is_some_and(|(known, _)| *known == size) {
            return;
        }
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("lattice graph depth"),
            size: wgpu::Extent3d {
                width: size.width.max(1),
                height: size.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: DEPTH,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            view_formats: &[],
        });
        self.depth = Some((
            size,
            texture.create_view(&wgpu::TextureViewDescriptor::default()),
        ));
    }
}

impl shader::Primitive for Picture {
    type Pipeline = Pipeline;

    fn prepare(
        &self,
        pipeline: &mut Pipeline,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        bounds: &Rectangle,
        viewport: &Viewport,
    ) {
        if pipeline.loaded.as_ref().map(|it| it.scene) != Some(self.scene.id) {
            pipeline.loaded = Some(Loaded::new(device, queue, &self.scene));
        }
        pipeline.used = true;
        pipeline.keep_pace(device, queue);
        let size = viewport.physical_size();
        pipeline.size_depth(device, size);
        let whole = Rectangle::new(
            iced::Point::ORIGIN,
            Size::new(size.width as f32, size.height as f32),
        );
        let at = *bounds * viewport.scale_factor();
        pipeline.at = at.intersection(&whole).unwrap_or_default();
        let (width, height) = (pipeline.at.width.max(1.0), pipeline.at.height.max(1.0));
        let frame = self.camera.frame();
        let direction = |it: [f32; 3]| [it[0], it[1], it[2], 0.0];
        let least = 2.0 * LEAST / (height * focal());
        let linear = if pipeline.linear { 1.0 } else { 0.0 };
        let rest = [
            direction(frame.right),
            direction(frame.up),
            direction(frame.back),
            [width, height, least, linear],
        ];
        let matrix = self.camera.matrix(width / height);
        let look = bytes(matrix.into_iter().chain(rest).flatten());
        queue.write_buffer(&pipeline.look, 0, &look);
    }

    fn render(
        &self,
        pipeline: &Pipeline,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        clip: &Rectangle<u32>,
    ) {
        let (Some((_, depth)), Some(loaded)) = (&pipeline.depth, &pipeline.loaded) else {
            return;
        };
        let at = pipeline.at;
        if at.width < 1.0 || at.height < 1.0 || clip.width == 0 || clip.height == 0 {
            return;
        }
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("lattice graph"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: depth,
                depth_ops: Some(wgpu::Operations {
                    load: wgpu::LoadOp::Clear(1.0),
                    store: wgpu::StoreOp::Discard,
                }),
                stencil_ops: None,
            }),
            timestamp_writes: None,
            occlusion_query_set: None,
        });
        pass.set_viewport(at.x, at.y, at.width, at.height, 0.0, 1.0);
        pass.set_scissor_rect(clip.x, clip.y, clip.width, clip.height);
        pass.set_bind_group(0, &pipeline.group, &[]);
        if loaded.triangles > 0 {
            pass.set_pipeline(&pipeline.solids);
            pass.set_vertex_buffer(0, loaded.corners.slice(..));
            pass.set_index_buffer(loaded.indices.slice(..), wgpu::IndexFormat::Uint32);
            pass.draw_indexed(0..loaded.triangles, 0, 0..1);
        }
        if loaded.count > 0 {
            pass.set_pipeline(&pipeline.balls);
            pass.set_vertex_buffer(0, loaded.nodes.slice(..));
            pass.draw(0..6, 0..loaded.count);
        }
    }
}

#[cfg(test)]
mod tests {
    use naga::valid::{Capabilities, ValidationFlags, Validator};

    use super::*;

    #[test]
    fn the_shader_is_valid_and_agrees_on_the_size_of_its_input() {
        let module = naga::front::wgsl::parse_str(include_str!("graph.wgsl")).unwrap();
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap();
        let (_, look) = module
            .types
            .iter()
            .find(|(_, it)| it.name.as_deref() == Some("Look"))
            .unwrap();
        assert_eq!(u64::from(look.inner.size(module.to_ctx())), LOOK);
    }
}
