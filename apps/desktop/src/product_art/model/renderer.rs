//! Off-screen wgpu renderer. The window stays on Slint's software backend.
//! All GPU work including readback happens on the product viewer thread.
use super::super::Pixels;
use super::{
    View,
    scene::{Scene, Vertex},
};
use glam::{Mat4, Vec3};
use std::{sync::mpsc, time::Duration};
use wgpu::{self as gpu, util::DeviceExt};

// Width is a multiple of 64 pixels so a row is already GPU copy aligned.
const WIDTH: u32 = 896;
const HEIGHT: u32 = 568;
const SIZE: gpu::Extent3d = gpu::Extent3d {
    width: WIDTH,
    height: HEIGHT,
    depth_or_array_layers: 1,
};
const FORMAT: gpu::TextureFormat = gpu::TextureFormat::Rgba8Unorm;
const DEPTH: gpu::TextureFormat = gpu::TextureFormat::Depth24Plus;
const SAMPLES: u32 = 4;

pub(super) struct Renderer {
    device: gpu::Device,
    queue: gpu::Queue,
    pipeline: gpu::RenderPipeline,
    bindings: gpu::BindGroup,
    camera: gpu::Buffer,
    vertices: gpu::Buffer,
    indices: gpu::Buffer,
    count: u32,
    samples: gpu::TextureView,
    depth: gpu::TextureView,
    color: gpu::Texture,
    resolve: gpu::TextureView,
    output: gpu::Buffer,
}

fn texture(format: gpu::TextureFormat) -> gpu::TextureDescriptor<'static> {
    gpu::TextureDescriptor {
        label: None,
        size: SIZE,
        mip_level_count: 1,
        sample_count: SAMPLES,
        dimension: gpu::TextureDimension::D2,
        format,
        usage: gpu::TextureUsages::RENDER_ATTACHMENT,
        view_formats: &[],
    }
}

impl Renderer {
    pub fn new(scene: Scene) -> Option<Self> {
        let instance = gpu::Instance::new(gpu::InstanceDescriptor::new_without_display_handle());
        let adapter = pollster::block_on(instance.request_adapter(&gpu::RequestAdapterOptions {
            power_preference: gpu::PowerPreference::LowPower,
            ..Default::default()
        }))
        .ok()?;
        let (device, queue) =
            pollster::block_on(adapter.request_device(&gpu::DeviceDescriptor::default())).ok()?;
        let shader = device.create_shader_module(gpu::include_wgsl!("studio.wgsl"));
        let pipeline = device.create_render_pipeline(&gpu::RenderPipelineDescriptor {
            label: Some("HeyMelody glTF"), layout: None,
            vertex: gpu::VertexState {
                module:&shader, entry_point: Some("vertex_main"), compilation_options: Default::default(),
                buffers: &[Some(gpu::VertexBufferLayout {
                    array_stride: size_of::<Vertex>() as u64,
                    step_mode: gpu::VertexStepMode::Vertex,
                    attributes:&gpu::vertex_attr_array![0=>Float32x3,1=>Float32x3,2=>Float32x4,3=>Float32x2],
                })]
            },
            fragment: Some(gpu::FragmentState {
                module: &shader, entry_point: Some("fragment_main"), compilation_options: Default::default(),
                targets:&[Some(FORMAT.into())],
            }),
            primitive:Default::default(),
            depth_stencil:Some(gpu::DepthStencilState {
                format: DEPTH, depth_write_enabled:Some(true), depth_compare:Some(gpu::CompareFunction::Less),
                stencil:Default::default(), bias:Default::default(),
            }),
            multisample: gpu::MultisampleState { count:SAMPLES, ..Default::default() },
            multiview_mask:None, cache:None,
        });
        let make = |usage, contents| {
            device.create_buffer_init(&gpu::util::BufferInitDescriptor {
                label: None,
                usage,
                contents,
            })
        };
        let vertices = make(
            gpu::BufferUsages::VERTEX,
            bytemuck::cast_slice(&scene.vertices),
        );
        let indices = make(
            gpu::BufferUsages::INDEX,
            bytemuck::cast_slice(&scene.indices),
        );
        let count = scene.indices.len() as u32;
        let camera = make(
            gpu::BufferUsages::UNIFORM | gpu::BufferUsages::COPY_DST,
            &[0; 128],
        );
        let sampler = device.create_sampler(&gpu::SamplerDescriptor {
            min_filter: gpu::FilterMode::Linear,
            mag_filter: gpu::FilterMode::Linear,
            ..Default::default()
        });
        let mut maps = Vec::new();
        for (i, image) in scene.maps.into_iter().enumerate() {
            let format = if i == 0 || i == 3 {
                gpu::TextureFormat::Rgba8UnormSrgb
            } else {
                FORMAT
            };
            let tex = device.create_texture_with_data(
                &queue,
                &gpu::TextureDescriptor {
                    size: gpu::Extent3d {
                        width: image.width(),
                        height: image.height(),
                        depth_or_array_layers: 1,
                    },
                    sample_count: 1,
                    usage: gpu::TextureUsages::TEXTURE_BINDING,
                    ..texture(format)
                },
                gpu::util::TextureDataOrder::default(),
                image.as_raw(),
            );
            maps.push(tex.create_view(&Default::default()));
        }
        let mut entries = vec![
            gpu::BindGroupEntry {
                binding: 0,
                resource: camera.as_entire_binding(),
            },
            gpu::BindGroupEntry {
                binding: 1,
                resource: gpu::BindingResource::Sampler(&sampler),
            },
        ];
        for (i, map) in maps.iter().enumerate() {
            entries.push(gpu::BindGroupEntry {
                binding: i as u32 + 2,
                resource: gpu::BindingResource::TextureView(map),
            });
        }
        let bindings = device.create_bind_group(&gpu::BindGroupDescriptor {
            label: None,
            layout: &pipeline.get_bind_group_layout(0),
            entries: &entries,
        });
        let target = |format| {
            device
                .create_texture(&texture(format))
                .create_view(&Default::default())
        };
        let depth = target(DEPTH);
        let samples = target(FORMAT);
        let color = device.create_texture(&gpu::TextureDescriptor {
            sample_count: 1,
            usage: gpu::TextureUsages::RENDER_ATTACHMENT | gpu::TextureUsages::COPY_SRC,
            ..texture(FORMAT)
        });
        let resolve = color.create_view(&Default::default());
        let output = device.create_buffer(&gpu::BufferDescriptor {
            label: None,
            size: u64::from(WIDTH * HEIGHT * 4),
            usage: gpu::BufferUsages::MAP_READ | gpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            device,
            queue,
            pipeline,
            bindings,
            camera,
            vertices,
            indices,
            count,
            samples,
            depth,
            color,
            resolve,
            output,
        })
    }

    pub fn frame(&self, view: View) -> Option<Pixels> {
        let world = Mat4::from_rotation_x(view.pitch) * Mat4::from_rotation_y(view.yaw);
        let clip = Mat4::perspective_rh(0.415, WIDTH as f32 / HEIGHT as f32, 0.1, 10.)
            * Mat4::from_translation(-5. * Vec3::Z);
        self.queue.write_buffer(
            &self.camera,
            0,
            bytemuck::cast_slice(&[world.to_cols_array(), clip.to_cols_array()]),
        );
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&gpu::RenderPassDescriptor {
                color_attachments: &[Some(gpu::RenderPassColorAttachment {
                    view: &self.samples,
                    resolve_target: Some(&self.resolve),
                    depth_slice: None,
                    ops: gpu::Operations {
                        load: gpu::LoadOp::Clear(gpu::Color::TRANSPARENT),
                        store: gpu::StoreOp::Discard,
                    },
                })],
                depth_stencil_attachment: Some(gpu::RenderPassDepthStencilAttachment {
                    view: &self.depth,
                    depth_ops: Some(gpu::Operations {
                        load: gpu::LoadOp::Clear(1.),
                        store: gpu::StoreOp::Discard,
                    }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bindings, &[]);
            pass.set_vertex_buffer(0, self.vertices.slice(..));
            pass.set_index_buffer(self.indices.slice(..), gpu::IndexFormat::Uint32);
            pass.draw_indexed(0..self.count, 0, 0..1);
        }
        encoder.copy_texture_to_buffer(
            self.color.as_image_copy(),
            gpu::TexelCopyBufferInfo {
                buffer: &self.output,
                layout: gpu::TexelCopyBufferLayout {
                    bytes_per_row: Some(WIDTH * 4),
                    ..Default::default()
                },
            },
            SIZE,
        );
        let index = self.queue.submit([encoder.finish()]);
        let slice = self.output.slice(..);
        let (tx, rx) = mpsc::sync_channel(1);
        slice.map_async(gpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device
            .poll(gpu::PollType::Wait {
                submission_index: Some(index),
                timeout: Some(Duration::from_secs(4)),
            })
            .ok()?;
        rx.try_recv().ok()?.ok()?;
        let pixels = Pixels::clone_from_slice(&slice.get_mapped_range().ok()?, WIDTH, HEIGHT);
        self.output.unmap();
        Some(pixels)
    }
}
