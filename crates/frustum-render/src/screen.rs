//! Points and line segments drawn as screen-space quads.
//!
//! Point sizes and line widths are given in pixels, so each instance is
//! expanded to a quad in the vertex shader after projection. One pipeline
//! type serves both: it draws six vertices per instance and differs only in
//! its shader and instance layout.

use bytemuck::{Pod, Zeroable};
use glam::Mat4;
use std::borrow::Cow;
use wgpu::util::DeviceExt;

/// Format of the colour target all pipelines render into. Fragment shaders
/// output linear colour and the target stores it sRGB-encoded.
pub(crate) const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

/// Format of the depth buffer.
pub(crate) const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Compile a shader from the shared colour conversion functions followed
/// by `parts`.
pub(crate) fn create_shader(device: &wgpu::Device, label: &str, parts: &[&str]) -> wgpu::ShaderModule {
    let mut source = String::from(include_str!("shaders/color.wgsl"));
    for part in parts {
        source.push('\n');
        source.push_str(part);
    }
    device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some(label),
        source: wgpu::ShaderSource::Wgsl(Cow::Owned(source)),
    })
}

/// One point: a disc of `size` pixels diameter centred on `position`.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct PointInstance {
    pub position: [f32; 3],
    pub size: f32,
    /// sRGB colour.
    pub color: [f32; 3],
}

impl PointInstance {
    const ATTRIBS: [wgpu::VertexAttribute; 3] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32, 2 => Float32x3];
}

/// One line segment, `width` pixels wide.
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub(crate) struct SegmentInstance {
    pub start: [f32; 3],
    pub end: [f32; 3],
    /// sRGB colour.
    pub color: [f32; 3],
    pub width: f32,
}

impl SegmentInstance {
    const ATTRIBS: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32];
}

/// An instance type with its vertex layout and the shader that expands it.
pub(crate) trait QuadInstance: Pod {
    const LABEL: &'static str;
    const SHADER: &'static str;
    const ATTRIBS: &'static [wgpu::VertexAttribute];
}

impl QuadInstance for PointInstance {
    const LABEL: &'static str = "Point Sprite";
    const SHADER: &'static str = include_str!("shaders/point_sprite.wgsl");
    const ATTRIBS: &'static [wgpu::VertexAttribute] = &PointInstance::ATTRIBS;
}

impl QuadInstance for SegmentInstance {
    const LABEL: &'static str = "Line Quad";
    const SHADER: &'static str = include_str!("shaders/line_quad.wgsl");
    const ATTRIBS: &'static [wgpu::VertexAttribute] = &SegmentInstance::ATTRIBS;
}

#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct ScreenUniforms {
    view_proj: [[f32; 4]; 4],
    /// xy = render target size in pixels.
    viewport: [f32; 4],
}

/// Pipeline drawing one screen-space quad per instance of `T`.
pub(crate) struct ScreenQuadPipeline<T: QuadInstance> {
    pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    instance: std::marker::PhantomData<T>,
}

impl<T: QuadInstance> ScreenQuadPipeline<T> {
    pub fn new(device: &wgpu::Device) -> Self {
        let shader = create_shader(device, T::LABEL, &[include_str!("shaders/screen.wgsl"), T::SHADER]);

        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(T::LABEL),
            size: std::mem::size_of::<ScreenUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some(T::LABEL),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some(T::LABEL),
            layout: &bind_group_layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: uniform_buffer.as_entire_binding(),
            }],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(T::LABEL),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(T::LABEL),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[wgpu::VertexBufferLayout {
                    array_stride: std::mem::size_of::<T>() as wgpu::BufferAddress,
                    step_mode: wgpu::VertexStepMode::Instance,
                    attributes: T::ATTRIBS,
                }],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: Some(wgpu::BlendState::REPLACE),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
                cull_mode: None,
                ..Default::default()
            },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: DEPTH_FORMAT,
                depth_write_enabled: true,
                depth_compare: wgpu::CompareFunction::Less,
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState::default(),
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        Self {
            pipeline,
            uniform_buffer,
            bind_group,
            instance: std::marker::PhantomData,
        }
    }

    /// Draw `instances` into a render target of `viewport` pixels.
    pub fn render<'a>(
        &'a self,
        render_pass: &mut wgpu::RenderPass<'a>,
        queue: &wgpu::Queue,
        device: &wgpu::Device,
        instances: &[T],
        view_proj: Mat4,
        viewport: [u32; 2],
    ) {
        if instances.is_empty() {
            return;
        }

        let uniforms = ScreenUniforms {
            view_proj: view_proj.to_cols_array_2d(),
            viewport: [viewport[0] as f32, viewport[1] as f32, 0.0, 0.0],
        };
        queue.write_buffer(&self.uniform_buffer, 0, bytemuck::cast_slice(&[uniforms]));

        let instance_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some(T::LABEL),
            contents: bytemuck::cast_slice(instances),
            usage: wgpu::BufferUsages::VERTEX,
        });

        render_pass.set_pipeline(&self.pipeline);
        render_pass.set_bind_group(0, &self.bind_group, &[]);
        render_pass.set_vertex_buffer(0, instance_buffer.slice(..));
        render_pass.draw(0..6, 0..instances.len() as u32);
    }
}
