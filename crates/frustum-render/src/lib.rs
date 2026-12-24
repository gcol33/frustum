//! Frustum Render
//!
//! GPU rendering backend for Frustum using wgpu.

pub mod audit;
mod batch;
pub mod font;
pub mod invariants;
pub mod metrics;
pub mod primitives;
mod probes;
mod screen;

use bytemuck::{Pod, Zeroable};
use frustum_core::Scene;
use glam::{Mat4, Vec3};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use thiserror::Error;
use wgpu::util::DeviceExt;

pub use audit::AuditBundle;
pub use invariants::{compare_for_regression, RegressionResult, RegressionTolerance};
#[allow(deprecated)]
pub use primitives::SimpleVertex;
pub use primitives::{ExpandedLabel, TextVertex};

use batch::SceneBatches;
use screen::{PointInstance, ScreenQuadPipeline, SegmentInstance, COLOR_FORMAT, DEPTH_FORMAT};

/// Errors that can occur during rendering.
#[derive(Error, Debug)]
pub enum RenderError {
    #[error("Failed to create GPU adapter")]
    AdapterCreation,
    #[error("Failed to create GPU device: {0}")]
    DeviceCreation(#[from] wgpu::RequestDeviceError),
    #[error("Failed to encode PNG: {0}")]
    PngEncoding(#[from] image::ImageError),
    #[error("Buffer mapping failed")]
    BufferMapping,
    #[error("Invalid scene: {0}")]
    InvalidScene(#[from] frustum_core::SceneError),
}

/// Render configuration.
#[derive(Debug, Clone)]
pub struct RenderConfig {
    /// Output width in pixels.
    pub width: u32,
    /// Output height in pixels.
    pub height: u32,
    /// Background color as sRGB-encoded RGBA (0.0 to 1.0). An opaque
    /// background appears in the image with exactly these values.
    pub background: [f32; 4],
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            width: 800,
            height: 600,
            background: [1.0, 1.0, 1.0, 1.0],
        }
    }
}

/// Colormap coordinate of a vertex that takes its colour from `color`
/// rather than from a colormap table.
pub const NO_CMAP: [f32; 2] = [-1.0, -1.0];

/// Vertex with position, normal, color and colormap coordinate.
///
/// `cmap` is `[t, row]`: the fragment shader samples row `row` of the
/// colormap texture at `t` in [0, 1], interpolating `t` across the
/// triangle so a coarse mesh still shows the colormap exactly. A negative
/// `row` or `t` selects `color` instead. `color` is sRGB-encoded.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub color: [f32; 3],
    pub cmap: [f32; 2],
}

impl Vertex {
    const ATTRIBS: [wgpu::VertexAttribute; 4] =
        wgpu::vertex_attr_array![0 => Float32x3, 1 => Float32x3, 2 => Float32x3, 3 => Float32x2];

    fn desc() -> wgpu::VertexBufferLayout<'static> {
        wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<Vertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &Self::ATTRIBS,
        }
    }
}

/// Uniform buffer for view-projection matrix and lighting.
/// Aligned to WGSL rules: vec3 has 16-byte alignment.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct Uniforms {
    view_proj: [[f32; 4]; 4],  // 64 bytes
    light_dir: [f32; 4],       // 16 bytes: xyz = direction, w = intensity
    light_config: [f32; 4],    // 16 bytes: x = enabled (0 or 1), yzw unused
}

impl Uniforms {
    /// Uniforms for a frame; without a light, meshes are drawn unshaded.
    fn new(view_proj: Mat4, light: Option<&frustum_core::Light>) -> Self {
        let (direction, intensity, enabled) = match light {
            Some(l) => (l.direction, l.intensity, if l.enabled { 1.0 } else { 0.0 }),
            None => ([0.0, 0.0, 1.0], 0.0, 0.0),
        };
        Self {
            view_proj: view_proj.to_cols_array_2d(),
            light_dir: [direction[0], direction[1], direction[2], intensity],
            light_config: [enabled, 0.0, 0.0, 0.0],
        }
    }
}

/// Render metadata for debugging/reproducibility.
#[derive(Debug, Clone)]
pub struct RenderMetadata {
    pub backend: String,
    pub adapter_name: String,
}

/// Camera transform of a frame and the world-space camera axes that
/// billboards align to.
struct View {
    view_proj: Mat4,
    right: Vec3,
    up: Vec3,
}

impl View {
    fn of(camera: &frustum_core::Camera, config: &RenderConfig) -> Self {
        let aspect_ratio = config.width as f32 / config.height as f32;
        let (right, up) = compute_camera_basis(camera);
        Self {
            view_proj: camera.view_projection_matrix(aspect_ratio),
            right,
            up,
        }
    }
}

/// What is read back from a rendered frame.
struct Frame {
    /// RGBA8 pixels, sRGB-encoded, row by row from the top.
    pixels: Vec<u8>,
    /// Depth buffer in the same pixel order, when it was requested.
    depth: Option<Vec<f32>>,
}

/// Internal renderer state with mesh, point, line, and text pipelines.
struct Renderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    mesh_pipeline: wgpu::RenderPipeline,
    uniform_buffer: wgpu::Buffer,
    uniform_bind_group: wgpu::BindGroup,
    point_pipeline: ScreenQuadPipeline<PointInstance>,
    line_pipeline: ScreenQuadPipeline<SegmentInstance>,
    text_pipeline: primitives::TextPipeline,
    metadata: RenderMetadata,
}

impl Renderer {
    async fn new() -> Result<Self, RenderError> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::all(),
            ..Default::default()
        });

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                compatible_surface: None,
                force_fallback_adapter: false,
            })
            .await
            .ok_or(RenderError::AdapterCreation)?;

        let adapter_info = adapter.get_info();
        let metadata = RenderMetadata {
            backend: format!("{:?}", adapter_info.backend),
            adapter_name: adapter_info.name.clone(),
        };

        log::info!(
            "Using adapter: {} (backend: {:?})",
            adapter_info.name,
            adapter_info.backend
        );

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor::default(), None)
            .await?;

        let shader = screen::create_shader(&device, "Basic Shader", &[include_str!("shaders/basic.wgsl")]);

        // Create uniform buffer
        let uniform_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Uniform Buffer"),
            size: std::mem::size_of::<Uniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // Colormap texture: one row per colormap, sampled by the mesh shader
        let (cmap_view, cmap_sampler) = create_colormap_texture(&device, &queue);

        // Create bind group layout and bind group
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Uniform Bind Group Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let uniform_bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("Uniform Bind Group"),
            layout: &bind_group_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&cmap_view),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::Sampler(&cmap_sampler),
                },
            ],
        });

        // Create pipeline layout
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Render Pipeline Layout"),
            bind_group_layouts: &[&bind_group_layout],
            push_constant_ranges: &[],
        });

        // Create render pipeline
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("Render Pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[Vertex::desc()],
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
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: Some(wgpu::Face::Back),
                polygon_mode: wgpu::PolygonMode::Fill,
                unclipped_depth: false,
                conservative: false,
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

        let point_pipeline = ScreenQuadPipeline::new(&device);
        let line_pipeline = ScreenQuadPipeline::new(&device);
        let text_pipeline = primitives::TextPipeline::new(&device, &queue);

        Ok(Self {
            device,
            queue,
            mesh_pipeline: pipeline,
            uniform_buffer,
            uniform_bind_group,
            point_pipeline,
            line_pipeline,
            text_pipeline,
            metadata,
        })
    }

    /// A render target of the frame's size that can be read back.
    fn create_target(&self, label: &str, format: wgpu::TextureFormat, config: &RenderConfig) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: frame_extent(config),
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        })
    }

    /// Queue a copy of one aspect of a 4-byte-per-pixel target into a new
    /// buffer that [`Renderer::read_rows`] can read after submission.
    fn copy_to_buffer(
        &self,
        encoder: &mut wgpu::CommandEncoder,
        texture: &wgpu::Texture,
        aspect: wgpu::TextureAspect,
        config: &RenderConfig,
    ) -> wgpu::Buffer {
        let bytes_per_row = padded_bytes_per_row(config);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Readback Buffer"),
            size: (bytes_per_row * config.height) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(bytes_per_row),
                    rows_per_image: Some(config.height),
                },
            },
            frame_extent(config),
        );
        buffer
    }

    /// Read a buffer filled by [`Renderer::copy_to_buffer`], dropping the
    /// padding at the end of each row.
    fn read_rows(&self, buffer: &wgpu::Buffer, config: &RenderConfig) -> Result<Vec<u8>, RenderError> {
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |result| {
            let _ = tx.send(result);
        });
        self.device.poll(wgpu::Maintain::Wait);
        rx.recv()
            .map_err(|_| RenderError::BufferMapping)?
            .map_err(|_| RenderError::BufferMapping)?;

        let data = slice.get_mapped_range();
        let row_bytes = (config.width * 4) as usize;
        let mut rows = Vec::with_capacity(row_bytes * config.height as usize);
        for row in data.chunks(padded_bytes_per_row(config) as usize) {
            rows.extend_from_slice(&row[..row_bytes]);
        }
        drop(data);
        buffer.unmap();

        Ok(rows)
    }

    /// Draw meshes, points, lines and text into a new frame and read it
    /// back, with the depth buffer when `read_depth` is set.
    fn render_scene(
        &self,
        batches: &SceneBatches,
        view: &View,
        light: Option<&frustum_core::Light>,
        config: &RenderConfig,
        read_depth: bool,
    ) -> Result<Frame, RenderError> {
        let viewport = [config.width, config.height];

        let uniforms = Uniforms::new(view.view_proj, light);
        self.queue.write_buffer(&self.uniform_buffer, 0, bytemuck::cast_slice(&[uniforms]));

        let mesh_vertex_buffer = (!batches.mesh.is_empty()).then(|| {
            self.device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Mesh Vertex Buffer"),
                contents: bytemuck::cast_slice(&batches.mesh),
                usage: wgpu::BufferUsages::VERTEX,
            })
        });

        let texture = self.create_target("Output Texture", COLOR_FORMAT, config);
        let texture_view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let depth_texture = self.create_target("Depth Texture", DEPTH_FORMAT, config);
        let depth_view = depth_texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Render Encoder"),
        });

        {
            let mut render_pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("Render Pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &texture_view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear_color(config.background)),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth_view,
                    depth_ops: Some(wgpu::Operations {
                        load: wgpu::LoadOp::Clear(probes::FAR_DEPTH),
                        store: wgpu::StoreOp::Store,
                    }),
                    stencil_ops: None,
                }),
                timestamp_writes: None,
                occlusion_query_set: None,
            });

            if let Some(ref vb) = mesh_vertex_buffer {
                render_pass.set_pipeline(&self.mesh_pipeline);
                render_pass.set_bind_group(0, &self.uniform_bind_group, &[]);
                render_pass.set_vertex_buffer(0, vb.slice(..));
                render_pass.draw(0..batches.mesh.len() as u32, 0..1);
            }

            self.point_pipeline.render(&mut render_pass, &self.queue, &self.device, &batches.points, view.view_proj, viewport);
            self.line_pipeline.render(&mut render_pass, &self.queue, &self.device, &batches.segments, view.view_proj, viewport);
            self.text_pipeline.render(&mut render_pass, &self.queue, &self.device, &batches.labels, view.view_proj, view.right, view.up);
        }

        let color_buffer = self.copy_to_buffer(&mut encoder, &texture, wgpu::TextureAspect::All, config);
        let depth_buffer = read_depth
            .then(|| self.copy_to_buffer(&mut encoder, &depth_texture, wgpu::TextureAspect::DepthOnly, config));

        self.queue.submit(std::iter::once(encoder.finish()));

        let pixels = self.read_rows(&color_buffer, config)?;
        let depth = match depth_buffer {
            Some(buffer) => Some(
                self.read_rows(&buffer, config)?
                    .chunks_exact(4)
                    .map(|b| f32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
                    .collect(),
            ),
            None => None,
        };

        Ok(Frame { pixels, depth })
    }
}

fn frame_extent(config: &RenderConfig) -> wgpu::Extent3d {
    wgpu::Extent3d {
        width: config.width,
        height: config.height,
        depth_or_array_layers: 1,
    }
}

/// Row length of a 4-byte-per-pixel readback buffer, padded to the
/// alignment texture-to-buffer copies require.
fn padded_bytes_per_row(config: &RenderConfig) -> u32 {
    (config.width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
}

/// Decode an sRGB-encoded colour component to linear light.
fn srgb_to_linear(c: f32) -> f32 {
    let c = c.clamp(0.0, 1.0);
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// Clear value that makes the sRGB render target store `background`
/// unchanged: the target encodes what is written to it, so the colour is
/// decoded first. Alpha is stored as given.
fn clear_color(background: [f32; 4]) -> wgpu::Color {
    wgpu::Color {
        r: srgb_to_linear(background[0]) as f64,
        g: srgb_to_linear(background[1]) as f64,
        b: srgb_to_linear(background[2]) as f64,
        a: background[3] as f64,
    }
}

/// Render a scene to a PNG image.
///
/// This is the primary entry point for headless rendering. Colours of
/// materials, colormaps and the background are sRGB-encoded and appear in
/// the image unchanged where no lighting applies; Lambertian shading is
/// computed in linear light. Point sizes and line widths are in pixels.
///
/// Returns [`RenderError::InvalidScene`] when [`Scene::validate`] rejects
/// the scene.
pub fn render_to_png(scene: &Scene, config: &RenderConfig) -> Result<Vec<u8>, RenderError> {
    pollster::block_on(render_to_png_async(scene, config))
}

async fn render_to_png_async(scene: &Scene, config: &RenderConfig) -> Result<Vec<u8>, RenderError> {
    scene.validate()?;
    let renderer = Renderer::new().await?;

    let batches = batch::build_batches(scene);
    let view = View::of(&scene.camera, config);
    let frame = renderer.render_scene(&batches, &view, scene.light.as_ref(), config, false)?;

    encode_png(&frame.pixels, config.width, config.height)
}

/// Render a scene and produce an audit bundle for sanity checking.
///
/// Returns both the PNG data and a structured audit bundle containing
/// metadata, geometry probes, image metrics, and invariant check results.
pub fn render_with_audit(
    scene: &Scene,
    config: &RenderConfig,
) -> Result<(Vec<u8>, AuditBundle), RenderError> {
    pollster::block_on(render_with_audit_async(scene, config))
}

async fn render_with_audit_async(
    scene: &Scene,
    config: &RenderConfig,
) -> Result<(Vec<u8>, AuditBundle), RenderError> {
    use crate::audit::*;
    use frustum_core::scene::SceneElement;

    scene.validate()?;
    let renderer = Renderer::new().await?;

    let batches = batch::build_batches(scene);
    let view = View::of(&scene.camera, config);

    // Compute primitive counts
    let mut primitive_counts = PrimitiveCounts::default();
    for element in &scene.elements {
        match element {
            SceneElement::Mesh(mesh) => {
                primitive_counts.meshes += 1;
                primitive_counts.total_triangles += mesh.indices.len() as u32 / 3;
                primitive_counts.total_vertices += mesh.positions.len() as u32 / 3;
            }
            SceneElement::PointCloud(pc) => {
                primitive_counts.point_clouds += 1;
                primitive_counts.total_points += pc.positions.len() as u32 / 3;
            }
            SceneElement::Polyline(line) => {
                primitive_counts.polylines += 1;
                let vertex_count = line.positions.len() / 3;
                if vertex_count > 1 {
                    primitive_counts.total_line_segments += (vertex_count - 1) as u32;
                }
            }
            SceneElement::Axes(axes) => {
                // Axes expand into polylines
                let (polylines, _labels) = axes.expand();
                primitive_counts.polylines += polylines.len() as u32;
                for line in &polylines {
                    let vertex_count = line.positions.len() / 3;
                    if vertex_count > 1 {
                        primitive_counts.total_line_segments += (vertex_count - 1) as u32;
                    }
                }
            }
        }
    }

    // Compute scene hash
    let scene_json = scene.to_json().unwrap_or_default();
    let mut hasher = DefaultHasher::new();
    scene_json.hash(&mut hasher);
    let scene_hash = format!("{:016x}", hasher.finish());

    // Build metadata
    let metadata = RenderMetadata {
        scene_hash,
        schema_version: "frustum/scene/v1".to_string(),
        renderer_version: env!("CARGO_PKG_VERSION").to_string(),
        backend: renderer.metadata.backend.clone(),
        adapter: renderer.metadata.adapter_name.clone(),
        resolution: [config.width, config.height],
        camera: CameraSummary {
            projection: match scene.camera.projection {
                frustum_core::Projection::Perspective => "perspective".to_string(),
                frustum_core::Projection::Orthographic => "orthographic".to_string(),
            },
            position: scene.camera.position,
            target: scene.camera.target,
            near: scene.camera.near,
            far: scene.camera.far,
            fov_or_height: scene.camera.fov_or_height,
        },
        world_bounds: BoundsSummary {
            min: scene.bounds.min,
            max: scene.bounds.max,
            center: [
                (scene.bounds.min[0] + scene.bounds.max[0]) / 2.0,
                (scene.bounds.min[1] + scene.bounds.max[1]) / 2.0,
                (scene.bounds.min[2] + scene.bounds.max[2]) / 2.0,
            ],
            extent: [
                scene.bounds.max[0] - scene.bounds.min[0],
                scene.bounds.max[1] - scene.bounds.min[1],
                scene.bounds.max[2] - scene.bounds.min[2],
            ],
        },
        primitive_counts,
    };

    let frame = renderer.render_scene(&batches, &view, scene.light.as_ref(), config, true)?;

    let geometry = probes::geometry_probes(
        &batches,
        view.view_proj,
        frame.depth.as_deref().unwrap_or_default(),
    );

    let image_metrics = metrics::compute_image_metrics(
        &frame.pixels,
        config.width,
        config.height,
        config.background,
    );

    // Check invariants
    let invariants = invariants::check_all_invariants(scene, &metadata, &geometry, &image_metrics);

    // Build audit bundle
    let audit = AuditBundle {
        metadata,
        geometry,
        image_metrics,
        invariants,
    };

    // Encode to PNG
    let png_data = encode_png(&frame.pixels, config.width, config.height)?;

    Ok((png_data, audit))
}

/// Render a hardcoded triangle for testing the pipeline.
pub fn render_test_triangle(config: &RenderConfig) -> Result<Vec<u8>, RenderError> {
    pollster::block_on(render_test_triangle_async(config))
}

async fn render_test_triangle_async(config: &RenderConfig) -> Result<Vec<u8>, RenderError> {
    let renderer = Renderer::new().await?;

    log::info!(
        "Render metadata: backend={}, adapter={}",
        renderer.metadata.backend,
        renderer.metadata.adapter_name
    );

    // Hardcoded triangle in clip space (no transformation needed)
    // Normal points toward viewer (+Z)
    let normal = [0.0, 0.0, 1.0];
    let corner = |position, color| Vertex { position, normal, color, cmap: NO_CMAP };
    let batches = SceneBatches {
        mesh: vec![
            corner([0.0, 0.5, 0.0], [1.0, 0.0, 0.0]),
            corner([-0.5, -0.5, 0.0], [0.0, 1.0, 0.0]),
            corner([0.5, -0.5, 0.0], [0.0, 0.0, 1.0]),
        ],
        ..Default::default()
    };

    // Identity transform for clip-space vertices
    let view = View {
        view_proj: Mat4::IDENTITY,
        right: Vec3::X,
        up: Vec3::Y,
    };

    let frame = renderer.render_scene(&batches, &view, None, config, false)?;

    encode_png(&frame.pixels, config.width, config.height)
}

/// Compute camera basis vectors (right, up) for billboarding.
///
/// These are the world-space directions of the view-space X and Y axes,
/// read from the rows of the view matrix so that billboards share the
/// camera's orientation, including its `up` vector.
fn compute_camera_basis(camera: &frustum_core::Camera) -> (glam::Vec3, glam::Vec3) {
    let view = camera.view_matrix();
    (view.row(0).truncate(), view.row(1).truncate())
}

/// Upload the colormap tables as one sRGB-encoded RGBA8 texture, one row per
/// colormap in [`frustum_core::Colormap::ALL`] order, with a linear
/// clamp-to-edge sampler. Samples are decoded to linear light.
fn create_colormap_texture(device: &wgpu::Device, queue: &wgpu::Queue) -> (wgpu::TextureView, wgpu::Sampler) {
    use frustum_core::{Colormap, COLORMAP_TABLE_LEN};

    let rows = Colormap::ALL.len() as u32;
    let width = COLORMAP_TABLE_LEN as u32;
    let mut pixels = Vec::with_capacity((rows * width * 4) as usize);
    for cmap in Colormap::ALL.iter() {
        for rgb in cmap.table().iter() {
            for c in rgb {
                pixels.push((c.clamp(0.0, 1.0) * 255.0).round() as u8);
            }
            pixels.push(255);
        }
    }

    let size = wgpu::Extent3d { width, height: rows, depth_or_array_layers: 1 };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("Colormap Texture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(rows),
        },
        size,
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Colormap Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        address_mode_w: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        ..Default::default()
    });
    (view, sampler)
}

fn encode_png(pixels: &[u8], width: u32, height: u32) -> Result<Vec<u8>, RenderError> {
    use image::{ImageBuffer, Rgba};

    let img: ImageBuffer<Rgba<u8>, _> =
        ImageBuffer::from_raw(width, height, pixels.to_vec()).expect("Invalid image dimensions");

    let mut png_data = Vec::new();
    let mut cursor = std::io::Cursor::new(&mut png_data);
    img.write_to(&mut cursor, image::ImageFormat::Png)?;

    Ok(png_data)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_test_triangle() {
        let _ = env_logger::builder().is_test(true).try_init();

        let config = RenderConfig {
            width: 256,
            height: 256,
            background: [0.1, 0.1, 0.1, 1.0],
        };

        let png_data = render_test_triangle(&config).expect("Failed to render triangle");

        // PNG should start with magic bytes
        assert!(png_data.starts_with(&[0x89, 0x50, 0x4E, 0x47]));

        // Should be non-trivial size
        assert!(png_data.len() > 1000, "PNG seems too small");

        println!("Generated PNG: {} bytes", png_data.len());
    }

    #[test]
    fn test_camera_basis_follows_camera_up() {
        let mut camera = frustum_core::Camera::perspective([5.0, 0.0, 0.0], [0.0, 0.0, 0.0], 45.0);
        camera.up = [0.0, 0.0, 1.0];

        let (right, up) = compute_camera_basis(&camera);

        assert!((up - glam::Vec3::Z).length() < 1e-5, "up = {:?}", up);
        assert!((right - glam::Vec3::Y).length() < 1e-5, "right = {:?}", right);
    }

    #[test]
    fn test_camera_basis_matches_view_matrix() {
        let mut camera = frustum_core::Camera::perspective([1.0, 4.0, 2.0], [0.0, 0.5, 0.0], 45.0);
        camera.up = [0.2, 0.1, 1.0];

        let (right, up) = compute_camera_basis(&camera);
        let view = camera.view_matrix();

        let right_view = view.transform_vector3(right);
        let up_view = view.transform_vector3(up);
        assert!((right_view - glam::Vec3::X).length() < 1e-5, "right in view space = {:?}", right_view);
        assert!((up_view - glam::Vec3::Y).length() < 1e-5, "up in view space = {:?}", up_view);
    }

    #[test]
    fn test_camera_basis_top_down_view_is_finite() {
        let mut camera = frustum_core::Camera::orthographic([0.0, 5.0, 0.0], [0.0, 0.0, 0.0], 4.0);
        camera.up = [0.0, 0.0, -1.0];

        let (right, up) = compute_camera_basis(&camera);

        assert!(right.is_finite() && up.is_finite(), "right = {:?}, up = {:?}", right, up);
        assert!((right - glam::Vec3::X).length() < 1e-5, "right = {:?}", right);
        assert!((up - glam::Vec3::NEG_Z).length() < 1e-5, "up = {:?}", up);
    }
}
