//! A [`wgpu`] renderer for iced.
//!
//! [`wgpu`] supports most modern graphics backends: Vulkan, Metal, DX11, and
//! DX12 (OpenGL and WebGL are still WIP). Additionally, it will support the
//! incoming [WebGPU API].
//!
//! Currently, `iced_wgpu` supports the following primitives:
//! - Text, which is rendered using [`glyphon`].
//! - Quads or rectangles, with rounded borders and a solid background color.
//! - Clip areas, useful to implement scrollables or hide overflowing content.
//! - Images and SVG, loaded from memory or the file system.
//! - Meshes of triangles, useful to draw geometry freely.
//!
//! [`wgpu`]: https://github.com/gfx-rs/wgpu-rs
//! [WebGPU API]: https://gpuweb.github.io/gpuweb/
//! [`glyphon`]: https://github.com/grovesNL/glyphon
#![cfg_attr(docsrs, feature(doc_cfg))]
#![allow(missing_docs)]
pub mod layer;
pub mod primitive;
pub mod settings;
pub mod window;

#[cfg(feature = "geometry")]
pub mod geometry;

mod buffer;
mod color;
mod engine;
mod group;
mod quad;
mod text;
mod triangle;

#[cfg(any(feature = "image", feature = "svg"))]
#[path = "image/mod.rs"]
mod image;

#[cfg(not(any(feature = "image", feature = "svg")))]
#[path = "image/null.rs"]
mod image;

use buffer::Buffer;

use iced_debug as debug;
pub use iced_graphics as graphics;
pub use iced_graphics::core;

pub use wgpu;

pub use engine::Engine;
pub use layer::Layer;
pub use primitive::Primitive;
pub use settings::Settings;

#[cfg(feature = "geometry")]
pub use geometry::Geometry;

use crate::core::renderer;
use crate::core::{
    Background, Color, Font, Pixels, Point, Rectangle, Size, Transformation,
};
use crate::graphics::mesh;
use crate::graphics::text::{Editor, Paragraph};
use crate::graphics::{Shell, Viewport};

/// A [`wgpu`] graphics renderer for `iced`.
///
/// [`wgpu`]: https://github.com/gfx-rs/wgpu-rs
pub struct Renderer {
    engine: Engine,

    /// The textures groups are drawn into, kept from frame to frame.
    targets: Targets,
    group: group::State,

    default_font: Font,
    default_text_size: Pixels,
    layers: layer::Stack,

    quad: quad::State,
    triangle: triangle::State,
    text: text::State,
    text_viewport: text::Viewport,

    #[cfg(any(feature = "svg", feature = "image"))]
    image: image::State,

    // TODO: Centralize all the image feature handling
    #[cfg(any(feature = "svg", feature = "image"))]
    image_cache: std::cell::RefCell<image::Cache>,

    staging_belt: wgpu::util::StagingBelt,
}

impl Renderer {
    pub fn new(
        engine: Engine,
        default_font: Font,
        default_text_size: Pixels,
    ) -> Self {
        Self {
            targets: Targets::default(),
            group: group::State::new(&engine.device),
            default_font,
            default_text_size,
            layers: layer::Stack::new(),

            quad: quad::State::new(),
            triangle: triangle::State::new(
                &engine.device,
                &engine.triangle_pipeline,
            ),
            text: text::State::new(),
            text_viewport: engine.text_pipeline.create_viewport(&engine.device),

            #[cfg(any(feature = "svg", feature = "image"))]
            image: image::State::new(),

            #[cfg(any(feature = "svg", feature = "image"))]
            image_cache: std::cell::RefCell::new(engine.create_image_cache()),

            // TODO: Resize belt smartly (?)
            // It would be great if the `StagingBelt` API exposed methods
            // for introspection to detect when a resize may be worth it.
            staging_belt: wgpu::util::StagingBelt::new(
                buffer::MAX_WRITE_SIZE as u64,
            ),

            engine,
        }
    }

    fn draw(
        &mut self,
        clear_color: Option<Color>,
        target: &wgpu::TextureView,
        viewport: &Viewport,
    ) -> wgpu::CommandEncoder {
        let mut encoder = self.engine.device.create_command_encoder(
            &wgpu::CommandEncoderDescriptor {
                label: Some("iced_wgpu encoder"),
            },
        );

        self.prepare(&mut encoder, viewport);
        self.render(&mut encoder, target, clear_color, viewport);

        self.quad.trim();
        self.triangle.trim();
        self.text.trim();

        // TODO: Provide window id (?)
        self.engine.trim();

        #[cfg(any(feature = "svg", feature = "image"))]
        {
            self.image.trim();
            self.image_cache.borrow_mut().trim();
        }

        encoder
    }

    pub fn present(
        &mut self,
        clear_color: Option<Color>,
        _format: wgpu::TextureFormat,
        frame: &wgpu::TextureView,
        viewport: &Viewport,
    ) -> wgpu::SubmissionIndex {
        let encoder = self.draw(clear_color, frame, viewport);

        self.staging_belt.finish();
        let submission = self.engine.queue.submit([encoder.finish()]);
        self.staging_belt.recall();
        submission
    }

    /// Renders the current surface to an offscreen buffer.
    ///
    /// Returns RGBA bytes of the texture data.
    pub fn screenshot(
        &mut self,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        #[derive(Clone, Copy, Debug)]
        struct BufferDimensions {
            width: u32,
            height: u32,
            unpadded_bytes_per_row: usize,
            padded_bytes_per_row: usize,
        }

        impl BufferDimensions {
            fn new(size: Size<u32>) -> Self {
                let unpadded_bytes_per_row = size.width as usize * 4; //slice of buffer per row; always RGBA
                let alignment = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize; //256
                let padded_bytes_per_row_padding = (alignment
                    - unpadded_bytes_per_row % alignment)
                    % alignment;
                let padded_bytes_per_row =
                    unpadded_bytes_per_row + padded_bytes_per_row_padding;

                Self {
                    width: size.width,
                    height: size.height,
                    unpadded_bytes_per_row,
                    padded_bytes_per_row,
                }
            }
        }

        let dimensions = BufferDimensions::new(viewport.physical_size());

        let texture_extent = wgpu::Extent3d {
            width: dimensions.width,
            height: dimensions.height,
            depth_or_array_layers: 1,
        };

        let texture =
            self.engine.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("iced_wgpu.offscreen.source_texture"),
                size: texture_extent,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: self.engine.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT
                    | wgpu::TextureUsages::COPY_SRC
                    | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            });

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());

        let mut encoder = self.draw(Some(background_color), &view, viewport);

        let texture = crate::color::convert(
            &self.engine.device,
            &mut encoder,
            texture,
            if graphics::color::GAMMA_CORRECTION {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
        );

        let output_buffer =
            self.engine.device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("iced_wgpu.offscreen.output_texture_buffer"),
                size: (dimensions.padded_bytes_per_row
                    * dimensions.height as usize) as u64,
                usage: wgpu::BufferUsages::MAP_READ
                    | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });

        encoder.copy_texture_to_buffer(
            texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &output_buffer,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(dimensions.padded_bytes_per_row as u32),
                    rows_per_image: None,
                },
            },
            texture_extent,
        );

        self.staging_belt.finish();
        let index = self.engine.queue.submit([encoder.finish()]);
        self.staging_belt.recall();

        let slice = output_buffer.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});

        let _ = self.engine.device.poll(wgpu::PollType::Wait {
            submission_index: Some(index),
            timeout: None,
        });

        let mapped_buffer = slice.get_mapped_range();

        mapped_buffer.chunks(dimensions.padded_bytes_per_row).fold(
            vec![],
            |mut acc, row| {
                acc.extend(&row[..dimensions.unpadded_bytes_per_row]);
                acc
            },
        )
    }

    fn prepare(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        viewport: &Viewport,
    ) {
        let scale_factor = viewport.scale_factor();

        self.text_viewport
            .update(&self.engine.queue, viewport.physical_size());

        let physical_bounds = Rectangle::<f32>::from(Rectangle::with_size(
            viewport.physical_size(),
        ));

        self.layers.merge();

        for layer in self.layers.iter() {
            let clip_bounds = layer.bounds * scale_factor;

            if physical_bounds
                .intersection(&clip_bounds)
                .and_then(Rectangle::snap)
                .is_none()
            {
                continue;
            }

            if !layer.quads.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Quad);

                self.quad.prepare(
                    &self.engine.quad_pipeline,
                    &self.engine.device,
                    &mut self.staging_belt,
                    encoder,
                    &layer.quads,
                    viewport.projection(),
                    scale_factor,
                );

                prepare_span.finish();
            }

            if !layer.triangles.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Triangle);

                self.triangle.prepare(
                    &self.engine.triangle_pipeline,
                    &self.engine.device,
                    &mut self.staging_belt,
                    encoder,
                    &layer.triangles,
                    Transformation::scale(scale_factor),
                    viewport.physical_size(),
                );

                prepare_span.finish();
            }

            if !layer.primitives.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Shader);

                let mut primitive_storage = self
                    .engine
                    .primitive_storage
                    .write()
                    .expect("Write primitive storage");

                for instance in &layer.primitives {
                    instance.primitive.prepare(
                        &mut primitive_storage,
                        &self.engine.device,
                        &self.engine.queue,
                        self.engine.format,
                        &instance.bounds,
                        viewport,
                    );
                }

                prepare_span.finish();
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Image);

                self.image.prepare(
                    &self.engine.image_pipeline,
                    &self.engine.device,
                    &mut self.staging_belt,
                    encoder,
                    &mut self.image_cache.borrow_mut(),
                    &layer.images,
                    viewport.projection(),
                    scale_factor,
                );

                prepare_span.finish();
            }

            if !layer.text.is_empty() {
                let prepare_span = debug::prepare(debug::Primitive::Text);

                self.text.prepare(
                    &self.engine.text_pipeline,
                    &self.engine.device,
                    &self.engine.queue,
                    &self.text_viewport,
                    encoder,
                    &layer.text,
                    layer.bounds,
                    Transformation::scale(scale_factor),
                );

                prepare_span.finish();
            }
        }
    }

    fn render(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::TextureView,
        clear_color: Option<Color>,
        viewport: &Viewport,
    ) {
        use std::mem::ManuallyDrop;

        if self.layers.has_groups() {
            self.render_with_groups(encoder, frame, clear_color, viewport);
            return;
        }

        let mut render_pass = ManuallyDrop::new(encoder.begin_render_pass(
            &wgpu::RenderPassDescriptor {
                label: Some("iced_wgpu render pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: frame,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: match clear_color {
                            Some(background_color) => wgpu::LoadOp::Clear({
                                let [r, g, b, a] =
                                    graphics::color::pack(background_color)
                                        .components();

                                wgpu::Color {
                                    r: f64::from(r),
                                    g: f64::from(g),
                                    b: f64::from(b),
                                    a: f64::from(a),
                                }
                            }),
                            None => wgpu::LoadOp::Load,
                        },
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            },
        ));

        let mut quad_layer = 0;
        let mut mesh_layer = 0;
        let mut text_layer = 0;

        #[cfg(any(feature = "svg", feature = "image"))]
        let mut image_layer = 0;

        let scale_factor = viewport.scale_factor();
        let physical_bounds = Rectangle::<f32>::from(Rectangle::with_size(
            viewport.physical_size(),
        ));

        let scale = Transformation::scale(scale_factor);

        for layer in self.layers.iter() {
            let Some(physical_bounds) =
                physical_bounds.intersection(&(layer.bounds * scale_factor))
            else {
                continue;
            };

            let Some(scissor_rect) = physical_bounds.snap() else {
                continue;
            };

            if !layer.quads.is_empty() {
                let render_span = debug::render(debug::Primitive::Quad);
                self.quad.render(
                    &self.engine.quad_pipeline,
                    quad_layer,
                    scissor_rect,
                    &layer.quads,
                    &mut render_pass,
                );
                render_span.finish();

                quad_layer += 1;
            }

            if !layer.triangles.is_empty() {
                let _ = ManuallyDrop::into_inner(render_pass);

                let render_span = debug::render(debug::Primitive::Triangle);
                mesh_layer += self.triangle.render(
                    &self.engine.triangle_pipeline,
                    encoder,
                    frame,
                    mesh_layer,
                    &layer.triangles,
                    physical_bounds,
                    scale,
                );
                render_span.finish();

                render_pass = ManuallyDrop::new(encoder.begin_render_pass(
                    &wgpu::RenderPassDescriptor {
                        label: Some("iced_wgpu render pass"),
                        color_attachments: &[Some(
                            wgpu::RenderPassColorAttachment {
                                view: frame,
                                depth_slice: None,
                                resolve_target: None,
                                ops: wgpu::Operations {
                                    load: wgpu::LoadOp::Load,
                                    store: wgpu::StoreOp::Store,
                                },
                            },
                        )],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                    },
                ));
            }

            if !layer.primitives.is_empty() {
                let render_span = debug::render(debug::Primitive::Shader);

                let primitive_storage = self
                    .engine
                    .primitive_storage
                    .read()
                    .expect("Read primitive storage");

                let mut need_render = Vec::new();

                for instance in &layer.primitives {
                    let bounds = instance.bounds * scale;

                    if let Some(clip_bounds) = (instance.bounds * scale)
                        .intersection(&physical_bounds)
                        .and_then(Rectangle::snap)
                    {
                        render_pass.set_viewport(
                            bounds.x,
                            bounds.y,
                            bounds.width,
                            bounds.height,
                            0.0,
                            1.0,
                        );

                        render_pass.set_scissor_rect(
                            clip_bounds.x,
                            clip_bounds.y,
                            clip_bounds.width,
                            clip_bounds.height,
                        );

                        let drawn = instance
                            .primitive
                            .draw(&primitive_storage, &mut render_pass);

                        if !drawn {
                            need_render.push((instance, clip_bounds));
                        }
                    }
                }

                render_pass.set_viewport(
                    0.0,
                    0.0,
                    viewport.physical_width() as f32,
                    viewport.physical_height() as f32,
                    0.0,
                    1.0,
                );

                render_pass.set_scissor_rect(
                    0,
                    0,
                    viewport.physical_width(),
                    viewport.physical_height(),
                );

                if !need_render.is_empty() {
                    let _ = ManuallyDrop::into_inner(render_pass);

                    for (instance, clip_bounds) in need_render {
                        instance.primitive.render(
                            &primitive_storage,
                            encoder,
                            frame,
                            &clip_bounds,
                        );
                    }

                    render_pass = ManuallyDrop::new(encoder.begin_render_pass(
                        &wgpu::RenderPassDescriptor {
                            label: Some("iced_wgpu render pass"),
                            color_attachments: &[Some(
                                wgpu::RenderPassColorAttachment {
                                    view: frame,
                                    depth_slice: None,
                                    resolve_target: None,
                                    ops: wgpu::Operations {
                                        load: wgpu::LoadOp::Load,
                                        store: wgpu::StoreOp::Store,
                                    },
                                },
                            )],
                            depth_stencil_attachment: None,
                            timestamp_writes: None,
                            occlusion_query_set: None,
                        },
                    ));
                }

                render_span.finish();
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);
                self.image.render(
                    &self.engine.image_pipeline,
                    image_layer,
                    scissor_rect,
                    &mut render_pass,
                );
                render_span.finish();

                image_layer += 1;
            }

            if !layer.text.is_empty() {
                let render_span = debug::render(debug::Primitive::Text);
                text_layer += self.text.render(
                    &self.engine.text_pipeline,
                    &self.text_viewport,
                    text_layer,
                    &layer.text,
                    scissor_rect,
                    &mut render_pass,
                );
                render_span.finish();
            }
        }

        let _ = ManuallyDrop::into_inner(render_pass);

        debug::layers_rendered(|| {
            self.layers
                .iter()
                .filter(|layer| {
                    !layer.is_empty()
                        && physical_bounds
                            .intersection(&(layer.bounds * scale_factor))
                            .is_some_and(|viewport| viewport.snap().is_some())
                })
                .count()
        });
    }
}

/// One offscreen render target and its cached group bind group.
#[derive(Debug)]
struct Target {
    _texture: wgpu::Texture,
    view: wgpu::TextureView,
    bind_group: wgpu::BindGroup,
}

/// A texture groups are drawn into, kept from frame to frame.
#[derive(Debug, Default)]
struct Targets {
    size: Size<u32>,
    uniform_version: u64,
    scene: Option<Target>,
    depths: Vec<Target>,
    blur: Option<BlurTargets>,
}

#[derive(Debug)]
struct BlurTargets {
    size: Size<u32>,
    a: Target,
    b: Target,
}

impl Targets {
    fn ensure(
        &mut self,
        device: &wgpu::Device,
        pipeline: &group::Pipeline,
        group_state: &group::State,
        format: wgpu::TextureFormat,
        size: Size<u32>,
        depths: usize,
        scene: bool,
    ) {
        if self.size != size {
            *self = Self::default();
            self.size = size;
            self.uniform_version = group_state.version();
        } else if self.uniform_version != group_state.version() {
            // The dynamic uniform buffer grew: rebuild bind groups without
            // reallocating the underlying textures.
            self.uniform_version = group_state.version();
            if let Some(target) = &mut self.scene {
                target.bind_group = pipeline.create_bind_group(
                    device,
                    group_state,
                    &target.view,
                );
            }
            for target in &mut self.depths {
                target.bind_group = pipeline.create_bind_group(
                    device,
                    group_state,
                    &target.view,
                );
            }
            if let Some(blur) = &mut self.blur {
                blur.a.bind_group = pipeline.create_bind_group(
                    device,
                    group_state,
                    &blur.a.view,
                );
                blur.b.bind_group = pipeline.create_bind_group(
                    device,
                    group_state,
                    &blur.b.view,
                );
            }
        }

        if scene && self.scene.is_none() {
            self.scene = Some(create_target(
                device,
                pipeline,
                group_state,
                format,
                size,
                "scene",
            ));
        }

        while self.depths.len() < depths {
            let depth = self.depths.len();
            self.depths.push(create_target(
                device,
                pipeline,
                group_state,
                format,
                size,
                &format!("group.{depth}"),
            ));
        }
    }

    /// Two textures at least `region` in size, to capture a backdrop into and
    /// to blur it between.
    fn blur_textures(
        &mut self,
        device: &wgpu::Device,
        pipeline: &group::Pipeline,
        group_state: &group::State,
        format: wgpu::TextureFormat,
        region: Size<u32>,
    ) -> (
        wgpu::TextureView,
        wgpu::BindGroup,
        wgpu::TextureView,
        wgpu::BindGroup,
        Size<u32>,
    ) {
        let reusable = self.blur.as_ref().is_some_and(|blur| {
            blur.size.width >= region.width && blur.size.height >= region.height
        });

        if !reusable {
            self.blur = Some(BlurTargets {
                size: region,
                a: create_target(
                    device,
                    pipeline,
                    group_state,
                    format,
                    region,
                    "group.blur.a",
                ),
                b: create_target(
                    device,
                    pipeline,
                    group_state,
                    format,
                    region,
                    "group.blur.b",
                ),
            });
        }

        let blur = self.blur.as_ref().expect("blur textures are created");

        (
            blur.a.view.clone(),
            blur.a.bind_group.clone(),
            blur.b.view.clone(),
            blur.b.bind_group.clone(),
            blur.size,
        )
    }
}

fn create_target(
    device: &wgpu::Device,
    pipeline: &group::Pipeline,
    group_state: &group::State,
    format: wgpu::TextureFormat,
    size: Size<u32>,
    name: &str,
) -> Target {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(&format!("iced_wgpu.group.{name}")),
        size: wgpu::Extent3d {
            width: size.width.max(1),
            height: size.height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    });

    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = pipeline.create_bind_group(device, group_state, &view);

    Target {
        _texture: texture,
        view,
        bind_group,
    }
}

fn clear_load(clear_color: Option<Color>) -> wgpu::LoadOp<wgpu::Color> {
    match clear_color {
        Some(background_color) => {
            let [r, g, b, a] =
                graphics::color::pack(background_color).components();

            wgpu::LoadOp::Clear(wgpu::Color {
                r: f64::from(r),
                g: f64::from(g),
                b: f64::from(b),
                a: f64::from(a),
            })
        }
        None => wgpu::LoadOp::Load,
    }
}

/// How much smaller than the frame a backdrop is captured at, so that the blur
/// stays between one and two texels of sigma.
fn blur_downscale(sigma: f32) -> u32 {
    if sigma <= 3.0 {
        1
    } else if sigma <= 6.0 {
        2
    } else if sigma <= 12.0 {
        4
    } else {
        8
    }
}

fn radii(radius: core::border::Radius, scale_factor: f32) -> [f32; 4] {
    let radius: [f32; 4] = radius.into();

    [
        radius[0] * scale_factor,
        radius[1] * scale_factor,
        radius[2] * scale_factor,
        radius[3] * scale_factor,
    ]
}

/// A group being recorded as the layers are walked.
struct Open {
    depth: usize,
    effect: renderer::Group,
    /// The group's bounds, in physical pixels.
    bounds: Rectangle,
    scissor: Option<Rectangle<u32>>,
    cleared: bool,
}

fn begin_render_pass<'a>(
    encoder: &'a mut wgpu::CommandEncoder,
    view: &'a wgpu::TextureView,
    load: wgpu::LoadOp<wgpu::Color>,
) -> wgpu::RenderPass<'a> {
    encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
        label: Some("iced_wgpu.group.layer"),
        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
            view,
            depth_slice: None,
            resolve_target: None,
            ops: wgpu::Operations {
                load,
                store: wgpu::StoreOp::Store,
            },
        })],
        depth_stencil_attachment: None,
        timestamp_writes: None,
        occlusion_query_set: None,
    })
}

impl Renderer {
    /// Renders the layers while compositing groups into textures of their own,
    /// and, when some group blurs its backdrop, rendering the frame into a
    /// texture too so that what was drawn below a group can be read back.
    fn render_with_groups(
        &mut self,
        encoder: &mut wgpu::CommandEncoder,
        frame: &wgpu::TextureView,
        clear_color: Option<Color>,
        viewport: &Viewport,
    ) {
        use std::mem::ManuallyDrop;

        let scale_factor = viewport.scale_factor();
        let physical_size = viewport.physical_size();
        let physical_bounds =
            Rectangle::<f32>::from(Rectangle::with_size(physical_size));
        let full_scissor = Rectangle {
            x: 0,
            y: 0,
            width: physical_size.width,
            height: physical_size.height,
        };
        let scale = Transformation::scale(scale_factor);

        let plan = self.layers.group_plan();
        let groups = self.layers.groups().to_vec();
        let layers = self.layers.as_slice();
        let max_depth = groups
            .iter()
            .map(|group| {
                let mut depth = 1;
                let mut parent = group.parent;

                while let Some(id) = parent {
                    depth += 1;
                    parent = groups[id].parent;
                }

                depth
            })
            .max()
            .unwrap_or(1);
        let has_backdrop =
            groups.iter().any(|group| group.effect.backdrop_blur > 0.0);

        // Each group uses at most 5 uniform draws (1 capture + 2 blur + 2
        // composite), plus 1 final scene blit when a backdrop is blurred.
        let max_slots = groups.len() * 5 + usize::from(has_backdrop);
        self.group.prepare_frame(&self.engine.device, max_slots);

        let mut targets = std::mem::take(&mut self.targets);

        targets.ensure(
            &self.engine.device,
            &self.engine.group_pipeline,
            &self.group,
            self.engine.format,
            physical_size,
            max_depth,
            has_backdrop,
        );

        // Every view and cached bind group a render pass uses is cloned up
        // front, so no pass borrows anything that has to move while it is
        // open. The frame (or the scene texture) comes first, then one texture
        // per nesting depth.
        let (base_view, scene_bind_group) = if has_backdrop {
            let scene =
                targets.scene.as_ref().expect("the scene target is created");
            (scene.view.clone(), Some(scene.bind_group.clone()))
        } else {
            (frame.clone(), None)
        };
        let views: Vec<wgpu::TextureView> = std::iter::once(base_view)
            .chain(targets.depths.iter().map(|target| target.view.clone()))
            .collect();
        let bind_groups: Vec<Option<wgpu::BindGroup>> =
            std::iter::once(scene_bind_group)
                .chain(
                    targets
                        .depths
                        .iter()
                        .map(|target| Some(target.bind_group.clone())),
                )
                .collect();

        let mut stack: Vec<Open> = Vec::new();
        let mut pass_view = 0;
        let mut render_pass = ManuallyDrop::new(begin_render_pass(
            encoder,
            &views[pass_view],
            clear_load(clear_color),
        ));

        let mut quad_layer = 0;
        let mut mesh_layer = 0;
        let mut text_layer = 0;

        #[cfg(any(feature = "svg", feature = "image"))]
        let mut image_layer = 0;

        for index in 0..=layers.len() {
            let (closes, opens, layer) = if index < layers.len() {
                let step = &plan.steps[index];
                (&step.closes[..], &step.opens[..], Some(&layers[index]))
            } else {
                (&plan.trailing[..], &[][..], None)
            };

            if !closes.is_empty() {
                let _ = ManuallyDrop::into_inner(render_pass);

                let (last_close, prior_closes) =
                    (closes.len() - 1, closes.len() - 1);
                let _ = last_close;

                for _ in 0..prior_closes {
                    let open = stack.pop().expect("groups are balanced");

                    if let Some(scissor) = open.scissor {
                        let (parent, parent_load) = match stack.last_mut() {
                            Some(parent) => {
                                let load = if parent.cleared {
                                    wgpu::LoadOp::Load
                                } else {
                                    parent.cleared = true;
                                    wgpu::LoadOp::Clear(
                                        wgpu::Color::TRANSPARENT,
                                    )
                                };
                                (parent.depth + 1, load)
                            }
                            None => (0, wgpu::LoadOp::Load),
                        };

                        let _ = composite_group_and_keep(
                            &self.engine.device,
                            &self.engine.group_pipeline,
                            self.engine.format,
                            &mut self.group,
                            encoder,
                            &mut targets,
                            &views,
                            &bind_groups,
                            parent,
                            parent_load,
                            physical_size,
                            physical_bounds,
                            &open,
                            scissor,
                            scale_factor,
                        );
                    }
                }

                // Composite the final close and keep its parent render pass open
                // when more layers remain, avoiding a redundant Store + Load
                // pass transition on the parent target.
                let open = stack.pop().expect("groups are balanced");
                let (view, load) = match stack.last_mut() {
                    Some(top) => {
                        let load = if top.cleared {
                            wgpu::LoadOp::Load
                        } else {
                            top.cleared = true;
                            wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                        };
                        (top.depth + 1, load)
                    }
                    None => (0, wgpu::LoadOp::Load),
                };

                let pass = if let Some(scissor) = open.scissor
                    && open.effect.opacity > 0.0
                {
                    if index < layers.len() {
                        composite_group_and_keep(
                            &self.engine.device,
                            &self.engine.group_pipeline,
                            self.engine.format,
                            &mut self.group,
                            encoder,
                            &mut targets,
                            &views,
                            &bind_groups,
                            view,
                            load,
                            physical_size,
                            physical_bounds,
                            &open,
                            scissor,
                            scale_factor,
                        )
                        .expect("opacity > 0 always returns a pass")
                    } else {
                        let _ = composite_group_and_keep(
                            &self.engine.device,
                            &self.engine.group_pipeline,
                            self.engine.format,
                            &mut self.group,
                            encoder,
                            &mut targets,
                            &views,
                            &bind_groups,
                            view,
                            load,
                            physical_size,
                            physical_bounds,
                            &open,
                            scissor,
                            scale_factor,
                        );
                        begin_render_pass(
                            encoder,
                            &views[view],
                            wgpu::LoadOp::Load,
                        )
                    }
                } else {
                    begin_render_pass(encoder, &views[view], load)
                };

                pass_view = view;
                render_pass = ManuallyDrop::new(pass);
            }

            for &group in opens {
                let depth = stack.len();
                let bounds = groups[group].bounds * scale_factor;
                let destination = groups[group].destination * scale_factor;
                let scissor = destination
                    .intersection(&physical_bounds)
                    .and_then(Rectangle::snap)
                    .filter(|rect| rect.width > 0 && rect.height > 0);

                stack.push(Open {
                    depth,
                    effect: groups[group].effect,
                    bounds,
                    scissor,
                    cleared: false,
                });
            }

            let Some(layer) = layer else {
                continue;
            };

            let Some(layer_bounds) =
                physical_bounds.intersection(&(layer.bounds * scale_factor))
            else {
                continue;
            };

            let Some(scissor_rect) = layer_bounds.snap() else {
                continue;
            };

            let target = match stack.last() {
                Some(top) => top.depth + 1,
                None => 0,
            };

            if target != pass_view {
                let _ = ManuallyDrop::into_inner(render_pass);

                let load = match stack.last_mut() {
                    Some(top) if !top.cleared => {
                        top.cleared = true;
                        wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT)
                    }
                    _ => wgpu::LoadOp::Load,
                };

                pass_view = target;
                render_pass = ManuallyDrop::new(begin_render_pass(
                    encoder,
                    &views[target],
                    load,
                ));
            }

            let target_view = &views[target];

            if !layer.quads.is_empty() {
                let render_span = debug::render(debug::Primitive::Quad);
                self.quad.render(
                    &self.engine.quad_pipeline,
                    quad_layer,
                    scissor_rect,
                    &layer.quads,
                    &mut render_pass,
                );
                render_span.finish();

                quad_layer += 1;
            }

            if !layer.triangles.is_empty() {
                let _ = ManuallyDrop::into_inner(render_pass);

                let render_span = debug::render(debug::Primitive::Triangle);
                mesh_layer += self.triangle.render(
                    &self.engine.triangle_pipeline,
                    encoder,
                    target_view,
                    mesh_layer,
                    &layer.triangles,
                    layer_bounds,
                    scale,
                );
                render_span.finish();

                render_pass = ManuallyDrop::new(begin_render_pass(
                    encoder,
                    target_view,
                    wgpu::LoadOp::Load,
                ));
            }

            if !layer.primitives.is_empty() {
                let render_span = debug::render(debug::Primitive::Shader);

                let primitive_storage = self
                    .engine
                    .primitive_storage
                    .read()
                    .expect("Read primitive storage");

                let mut need_render = Vec::new();

                for instance in &layer.primitives {
                    let bounds = instance.bounds * scale;

                    if let Some(clip_bounds) = (instance.bounds * scale)
                        .intersection(&layer_bounds)
                        .and_then(Rectangle::snap)
                    {
                        render_pass.set_viewport(
                            bounds.x,
                            bounds.y,
                            bounds.width,
                            bounds.height,
                            0.0,
                            1.0,
                        );

                        render_pass.set_scissor_rect(
                            clip_bounds.x,
                            clip_bounds.y,
                            clip_bounds.width,
                            clip_bounds.height,
                        );

                        let drawn = instance
                            .primitive
                            .draw(&primitive_storage, &mut render_pass);

                        if !drawn {
                            need_render.push((instance, clip_bounds));
                        }
                    }
                }

                render_pass.set_viewport(
                    0.0,
                    0.0,
                    viewport.physical_width() as f32,
                    viewport.physical_height() as f32,
                    0.0,
                    1.0,
                );

                render_pass.set_scissor_rect(
                    0,
                    0,
                    viewport.physical_width(),
                    viewport.physical_height(),
                );

                if !need_render.is_empty() {
                    let _ = ManuallyDrop::into_inner(render_pass);

                    for (instance, clip_bounds) in need_render {
                        instance.primitive.render(
                            &primitive_storage,
                            encoder,
                            target_view,
                            &clip_bounds,
                        );
                    }

                    render_pass = ManuallyDrop::new(begin_render_pass(
                        encoder,
                        target_view,
                        wgpu::LoadOp::Load,
                    ));
                }

                render_span.finish();
            }

            #[cfg(any(feature = "svg", feature = "image"))]
            if !layer.images.is_empty() {
                let render_span = debug::render(debug::Primitive::Image);
                self.image.render(
                    &self.engine.image_pipeline,
                    image_layer,
                    scissor_rect,
                    &mut render_pass,
                );
                render_span.finish();

                image_layer += 1;
            }

            if !layer.text.is_empty() {
                let render_span = debug::render(debug::Primitive::Text);
                text_layer += self.text.render(
                    &self.engine.text_pipeline,
                    &self.text_viewport,
                    text_layer,
                    &layer.text,
                    scissor_rect,
                    &mut render_pass,
                );
                render_span.finish();
            }
        }

        let _ = ManuallyDrop::into_inner(render_pass);

        // What was captured for blurring and compositing is in the scene
        // texture, not on screen yet.
        if has_backdrop {
            let full = Rectangle {
                x: 0.0,
                y: 0.0,
                width: physical_size.width as f32,
                height: physical_size.height as f32,
            };

            self.engine.group_pipeline.composite(
                &mut self.group,
                encoder,
                frame,
                wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                &[group::Draw {
                    bind_group: bind_groups[0]
                        .as_ref()
                        .expect("scene bind group exists"),
                    rect: full,
                    source_rect: full,
                    radii: [0.0; 4],
                    opacity: 1.0,
                    over_source: false,
                    inverse: Transformation::IDENTITY,
                    scissor: full_scissor,
                }],
            );
        }

        self.group.flush(&self.engine.queue);
        self.targets = targets;
    }
}

/// Puts a closed group back onto its parent and returns the open parent
/// render pass so the caller can continue drawing into it without an extra
/// Store + Load transition.
#[allow(clippy::too_many_arguments)]
fn composite_group_and_keep<'a>(
    device: &wgpu::Device,
    pipeline: &group::Pipeline,
    format: wgpu::TextureFormat,
    group_state: &mut group::State,
    encoder: &'a mut wgpu::CommandEncoder,
    targets: &mut Targets,
    views: &'a [wgpu::TextureView],
    bind_groups: &[Option<wgpu::BindGroup>],
    parent: usize,
    parent_load: wgpu::LoadOp<wgpu::Color>,
    physical_size: Size<u32>,
    physical_bounds: Rectangle,
    open: &Open,
    scissor: Rectangle<u32>,
    scale_factor: f32,
) -> Option<wgpu::RenderPass<'a>> {
    if open.effect.opacity <= 0.0 {
        return None;
    }

    let content_bg = bind_groups[open.depth + 1]
        .as_ref()
        .expect("group depth bind group exists");
    let parent_view = &views[parent];
    let corner_radii = radii(open.effect.border_radius, scale_factor);
    let inverse = Transformation::scale(scale_factor)
        * open.effect.transform.inverse()
        * Transformation::scale(1.0 / scale_factor);
    let full = Rectangle {
        x: 0.0,
        y: 0.0,
        width: physical_size.width as f32,
        height: physical_size.height as f32,
    };

    if open.effect.backdrop_blur > 0.0 {
        let sigma = open.effect.backdrop_blur * scale_factor;

        // Capture a little beyond the group, so that the blur reads real
        // pixels at its edges instead of clamping to the group's own.
        let padding = 3.0 * sigma;
        let capture = Rectangle {
            x: open.bounds.x - padding,
            y: open.bounds.y - padding,
            width: open.bounds.width + padding * 2.0,
            height: open.bounds.height + padding * 2.0,
        };
        let capture = capture
            .intersection(&physical_bounds)
            .unwrap_or(open.bounds);

        let downscale = blur_downscale(sigma);
        let region = Size::new(
            ((capture.width / downscale as f32).ceil() as u32).max(1),
            ((capture.height / downscale as f32).ceil() as u32).max(1),
        );

        let (a_view, a_bg, b_view, b_bg, frame) = targets.blur_textures(
            device,
            pipeline,
            group_state,
            format,
            region,
        );

        let region = [region.width as f32, region.height as f32];
        let frame = [frame.width as f32, frame.height as f32];
        let sigma = sigma / downscale as f32;
        let scene_bg =
            bind_groups[0].as_ref().expect("scene bind group exists");

        pipeline.capture(
            group_state,
            encoder,
            &a_view,
            frame,
            region,
            scene_bg,
            capture,
            [physical_size.width as f32, physical_size.height as f32],
        );

        pipeline.blur(
            group_state,
            encoder,
            &b_view,
            &a_bg,
            region,
            frame,
            [1.0, 0.0],
            sigma,
        );
        pipeline.blur(
            group_state,
            encoder,
            &a_view,
            &b_bg,
            region,
            frame,
            [0.0, 1.0],
            sigma,
        );

        let mut pass = begin_render_pass(encoder, parent_view, parent_load);
        pipeline.composite_into(
            group_state,
            &mut pass,
            &[
                group::Draw {
                    bind_group: &a_bg,
                    rect: open.bounds,
                    source_rect: capture,
                    radii: corner_radii,
                    opacity: open.effect.opacity,
                    over_source: true,
                    inverse,
                    scissor,
                },
                group::Draw {
                    bind_group: content_bg,
                    rect: open.bounds,
                    source_rect: full,
                    radii: corner_radii,
                    opacity: open.effect.opacity,
                    over_source: false,
                    inverse,
                    scissor,
                },
            ],
        );

        return Some(pass);
    }

    let mut pass = begin_render_pass(encoder, parent_view, parent_load);
    pipeline.composite_into(
        group_state,
        &mut pass,
        &[group::Draw {
            bind_group: content_bg,
            rect: open.bounds,
            source_rect: full,
            radii: corner_radii,
            opacity: open.effect.opacity,
            over_source: false,
            inverse,
            scissor,
        }],
    );
    Some(pass)
}

impl core::Renderer for Renderer {
    fn start_layer(&mut self, bounds: Rectangle) {
        self.layers.push_clip(bounds);
    }

    fn end_layer(&mut self) {
        self.layers.pop_clip();
    }

    fn start_transformation(&mut self, transformation: Transformation) {
        self.layers.push_transformation(transformation);
    }

    fn end_transformation(&mut self) {
        self.layers.pop_transformation();
    }

    fn fill_quad(
        &mut self,
        quad: core::renderer::Quad,
        background: impl Into<Background>,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_quad(quad, background.into(), transformation);
    }

    fn reset(&mut self, new_bounds: Rectangle) {
        self.layers.reset(new_bounds);
    }

    fn start_group(&mut self, bounds: Rectangle, group: renderer::Group) {
        self.layers.push_group(group, bounds);
    }

    fn end_group(&mut self) {
        self.layers.pop_group();
    }

    fn allocate_image(
        &mut self,
        _handle: &core::image::Handle,
        _callback: impl FnOnce(Result<core::image::Allocation, core::image::Error>)
        + Send
        + 'static,
    ) {
        #[cfg(feature = "image")]
        self.image_cache
            .get_mut()
            .allocate_image(_handle, _callback);
    }
}

impl core::text::Renderer for Renderer {
    type Font = Font;
    type Paragraph = Paragraph;
    type Editor = Editor;

    const ICON_FONT: Font = Font::with_name("Iced-Icons");
    const CHECKMARK_ICON: char = '\u{f00c}';
    const ARROW_DOWN_ICON: char = '\u{e800}';
    const ICED_LOGO: char = '\u{e801}';
    const SCROLL_UP_ICON: char = '\u{e802}';
    const SCROLL_DOWN_ICON: char = '\u{e803}';
    const SCROLL_LEFT_ICON: char = '\u{e804}';
    const SCROLL_RIGHT_ICON: char = '\u{e805}';

    fn default_font(&self) -> Self::Font {
        self.default_font
    }

    fn default_size(&self) -> Pixels {
        self.default_text_size
    }

    fn fill_paragraph(
        &mut self,
        text: &Self::Paragraph,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();

        layer.draw_paragraph(
            text,
            position,
            color,
            clip_bounds,
            transformation,
        );
    }

    fn fill_editor(
        &mut self,
        editor: &Self::Editor,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_editor(editor, position, color, clip_bounds, transformation);
    }

    fn fill_text(
        &mut self,
        text: core::Text,
        position: Point,
        color: Color,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text(text, position, color, clip_bounds, transformation);
    }
}

impl graphics::text::Renderer for Renderer {
    fn fill_raw(&mut self, raw: graphics::text::Raw) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_text_raw(raw, transformation);
    }
}

#[cfg(feature = "image")]
impl core::image::Renderer for Renderer {
    type Handle = core::image::Handle;

    fn load_image(
        &self,
        handle: &Self::Handle,
    ) -> Result<core::image::Allocation, core::image::Error> {
        self.image_cache.borrow_mut().load_image(
            &self.engine.device,
            &self.engine.queue,
            handle,
        )
    }

    fn measure_image(&self, handle: &Self::Handle) -> Option<core::Size<u32>> {
        self.image_cache.borrow_mut().measure_image(handle)
    }

    fn draw_image(
        &mut self,
        image: core::Image,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_raster(image, bounds, clip_bounds, transformation);
    }
}

#[cfg(feature = "svg")]
impl core::svg::Renderer for Renderer {
    fn measure_svg(&self, handle: &core::svg::Handle) -> core::Size<u32> {
        self.image_cache.borrow_mut().measure_svg(handle)
    }

    fn draw_svg(
        &mut self,
        svg: core::Svg,
        bounds: Rectangle,
        clip_bounds: Rectangle,
    ) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_svg(svg, bounds, clip_bounds, transformation);
    }
}

impl graphics::mesh::Renderer for Renderer {
    fn draw_mesh(&mut self, mesh: graphics::Mesh) {
        debug_assert!(
            !mesh.indices().is_empty(),
            "Mesh must not have empty indices"
        );

        debug_assert!(
            mesh.indices().len().is_multiple_of(3),
            "Mesh indices length must be a multiple of 3"
        );

        let (layer, transformation) = self.layers.current_mut();
        layer.draw_mesh(mesh, transformation);
    }

    fn draw_mesh_cache(&mut self, cache: mesh::Cache) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_mesh_cache(cache, transformation);
    }
}

#[cfg(feature = "geometry")]
impl graphics::geometry::Renderer for Renderer {
    type Geometry = Geometry;
    type Frame = geometry::Frame;

    fn new_frame(&self, bounds: Rectangle) -> Self::Frame {
        geometry::Frame::new(bounds)
    }

    fn draw_geometry(&mut self, geometry: Self::Geometry) {
        let (layer, transformation) = self.layers.current_mut();

        match geometry {
            Geometry::Live {
                meshes,
                images,
                text,
            } => {
                layer.draw_mesh_group(meshes, transformation);

                for image in images {
                    layer.draw_image(image, transformation);
                }

                layer.draw_text_group(text, transformation);
            }
            Geometry::Cached(cache) => {
                if let Some(meshes) = cache.meshes {
                    layer.draw_mesh_cache(meshes, transformation);
                }

                if let Some(images) = cache.images {
                    for image in images.iter().cloned() {
                        layer.draw_image(image, transformation);
                    }
                }

                if let Some(text) = cache.text {
                    layer.draw_text_cache(text, transformation);
                }
            }
        }
    }
}

impl primitive::Renderer for Renderer {
    fn draw_primitive(&mut self, bounds: Rectangle, primitive: impl Primitive) {
        let (layer, transformation) = self.layers.current_mut();
        layer.draw_primitive(bounds, primitive, transformation);
    }
}

impl graphics::compositor::Default for crate::Renderer {
    type Compositor = window::Compositor;
}

impl renderer::Headless for Renderer {
    async fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> Option<Self> {
        if backend.is_some_and(|backend| backend != "wgpu") {
            return None;
        }

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::from_env()
                .unwrap_or(wgpu::Backends::PRIMARY),
            flags: wgpu::InstanceFlags::empty(),
            ..wgpu::InstanceDescriptor::default()
        });

        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
            })
            .await
            .ok()?;

        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("iced_wgpu [headless]"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits {
                    max_bind_groups: 2,
                    ..wgpu::Limits::default()
                },
                memory_hints: wgpu::MemoryHints::MemoryUsage,
                trace: wgpu::Trace::Off,
                experimental_features: wgpu::ExperimentalFeatures::disabled(),
            })
            .await
            .ok()?;

        let engine = Engine::new(
            &adapter,
            device,
            queue,
            if graphics::color::GAMMA_CORRECTION {
                wgpu::TextureFormat::Rgba8UnormSrgb
            } else {
                wgpu::TextureFormat::Rgba8Unorm
            },
            Some(graphics::Antialiasing::MSAAx4),
            Shell::headless(),
        );

        Some(Self::new(engine, default_font, default_text_size))
    }

    fn name(&self) -> String {
        "wgpu".to_owned()
    }

    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8> {
        self.screenshot(
            &Viewport::with_physical_size(size, scale_factor),
            background_color,
        )
    }
}
