//! Put a group of primitives back onto its target as one picture: at an
//! opacity, inside a rounded rectangle, over a blurred backdrop.
//!
//! A group is first drawn into a texture of its own so that what its contents
//! overlap each other by is flattened before the effect applies. The effect is
//! then a quad, drawn with the pipelines here. A blurred backdrop is the same
//! story read from the other end: what was drawn below is captured at a smaller
//! size, blurred apart along each axis, and put back under the group.
use bytemuck::{Pod, Zeroable};
use std::borrow::Cow;

use iced_graphics::core::{Rectangle, Transformation};

/// The pipelines that composite groups and blur backdrops.
#[derive(Debug, Clone)]
pub struct Pipeline {
    composite: wgpu::RenderPipeline,
    capture: wgpu::RenderPipeline,
    blur: wgpu::RenderPipeline,
    layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
}

/// One texture put back onto a target.
#[derive(Debug)]
pub struct Draw<'a> {
    /// The texture to put back.
    pub source: &'a wgpu::TextureView,
    /// The group's bounds, in the target's physical pixels.
    pub rect: Rectangle,
    /// Where the texture is, in the target's physical pixels: the whole target
    /// for a group's own texture, the captured rectangle for a blurred
    /// backdrop.
    pub source_rect: Rectangle,
    /// The corner radii, in physical pixels: top-left, top-right,
    /// bottom-right, bottom-left.
    pub radii: [f32; 4],
    /// How opaque the quad is, from `0.0` to `1.0`.
    pub opacity: f32,
    /// Whether the texture spans `source_rect` rather than the whole target.
    pub over_source: bool,
    /// Maps destination pixels back to the source pixels to sample.
    pub inverse: Transformation,
    /// The part of the target the quad may touch, in its pixels.
    pub scissor: Rectangle<u32>,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CompositeUniform {
    rect: [f32; 4],
    source: [f32; 4],
    radii: [f32; 4],
    params: [f32; 4],
    inverse: [f32; 16],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct BlurUniform {
    capture: [f32; 4],
    target: [f32; 2],
    region: [f32; 2],
    frame: [f32; 2],
    direction: [f32; 2],
    sigma: f32,
    _padding: [f32; 3],
}

impl Pipeline {
    pub fn new(device: &wgpu::Device, format: wgpu::TextureFormat) -> Self {
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("iced_wgpu.group.sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..wgpu::SamplerDescriptor::default()
        });

        let layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                label: Some("iced_wgpu.group.layout"),
                entries: &[
                    wgpu::BindGroupLayoutEntry {
                        binding: 0,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Sampler(
                            wgpu::SamplerBindingType::Filtering,
                        ),
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 1,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Buffer {
                            ty: wgpu::BufferBindingType::Uniform,
                            has_dynamic_offset: false,
                            min_binding_size: None,
                        },
                        count: None,
                    },
                    wgpu::BindGroupLayoutEntry {
                        binding: 2,
                        visibility: wgpu::ShaderStages::FRAGMENT,
                        ty: wgpu::BindingType::Texture {
                            sample_type: wgpu::TextureSampleType::Float {
                                filterable: true,
                            },
                            view_dimension: wgpu::TextureViewDimension::D2,
                            multisampled: false,
                        },
                        count: None,
                    },
                ],
            });

        let pipeline_layout =
            device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                label: Some("iced_wgpu.group.pipeline_layout"),
                bind_group_layouts: &[&layout],
                push_constant_ranges: &[],
            });

        let composite_shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("iced_wgpu.group.composite.shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(
                    include_str!("shader/fullscreen.wgsl"),
                    "\n",
                    include_str!("shader/group.wgsl"),
                ))),
            });

        let blur_shader =
            device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("iced_wgpu.group.blur.shader"),
                source: wgpu::ShaderSource::Wgsl(Cow::Borrowed(concat!(
                    include_str!("shader/fullscreen.wgsl"),
                    "\n",
                    include_str!("shader/blur.wgsl"),
                ))),
            });

        let composite = create_pipeline(
            device,
            "iced_wgpu.group.composite",
            &pipeline_layout,
            &composite_shader,
            "fs_main",
            format,
            // Premultiplied over, so what is behind the group shows through.
            Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
        );

        // Capturing and blurring rewrite their region whole, so they replace
        // what a reused texture held rather than blending with it.
        let capture = create_pipeline(
            device,
            "iced_wgpu.group.capture",
            &pipeline_layout,
            &blur_shader,
            "fs_capture",
            format,
            None,
        );

        let blur = create_pipeline(
            device,
            "iced_wgpu.group.blur",
            &pipeline_layout,
            &blur_shader,
            "fs_blur",
            format,
            None,
        );

        Self {
            composite,
            capture,
            blur,
            layout,
            sampler,
        }
    }

    /// Puts the given textures back onto `target`, in order, in one pass.
    pub fn composite(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        load: wgpu::LoadOp<wgpu::Color>,
        draws: &[Draw<'_>],
    ) {
        if draws.is_empty() {
            return;
        }

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("iced_wgpu.group.composite"),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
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
        });

        pass.set_pipeline(&self.composite);

        for draw in draws {
            let uniform = CompositeUniform {
                rect: rect_array(draw.rect),
                source: rect_array(draw.source_rect),
                radii: draw.radii,
                params: [
                    draw.opacity,
                    if draw.over_source { 1.0 } else { 0.0 },
                    0.0,
                    0.0,
                ],
                inverse: *draw.inverse.as_ref(),
            };

            let bind_group =
                self.bind(device, bytemuck::bytes_of(&uniform), draw.source);

            pass.set_bind_group(0, &bind_group, &[]);

            pass.set_scissor_rect(
                draw.scissor.x,
                draw.scissor.y,
                draw.scissor.width,
                draw.scissor.height,
            );

            pass.draw(0..6, 0..1);
        }
    }

    /// Captures `capture` (in `source`'s physical pixels) into `target`, at
    /// `region` pixels.
    ///
    /// The region is the target's whole size while it is first used; a target
    /// reused for a smaller region keeps its allocation.
    pub fn capture(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        frame: [f32; 2],
        region: [f32; 2],
        source: &wgpu::TextureView,
        capture: Rectangle,
        target_size: [f32; 2],
    ) {
        let uniform = BlurUniform {
            capture: rect_array(capture),
            target: target_size,
            region,
            frame,
            direction: [0.0, 0.0],
            sigma: 0.0,
            _padding: [0.0; 3],
        };

        self.blur_pass(
            device,
            encoder,
            "iced_wgpu.group.capture",
            &self.capture,
            target,
            region,
            source,
            bytemuck::bytes_of(&uniform),
        );
    }

    /// Blurs `source` along `direction` into `target`, with a Gaussian of
    /// `sigma` texels.
    #[allow(clippy::too_many_arguments)]
    pub fn blur(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::TextureView,
        source: &wgpu::TextureView,
        region: [f32; 2],
        frame: [f32; 2],
        direction: [f32; 2],
        sigma: f32,
    ) {
        let uniform = BlurUniform {
            capture: [0.0; 4],
            target: [0.0; 2],
            region,
            frame,
            direction,
            sigma,
            _padding: [0.0; 3],
        };

        self.blur_pass(
            device,
            encoder,
            "iced_wgpu.group.blur",
            &self.blur,
            target,
            region,
            source,
            bytemuck::bytes_of(&uniform),
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn blur_pass(
        &self,
        device: &wgpu::Device,
        encoder: &mut wgpu::CommandEncoder,
        label: &'static str,
        pipeline: &wgpu::RenderPipeline,
        target: &wgpu::TextureView,
        region: [f32; 2],
        source: &wgpu::TextureView,
        uniform: &[u8],
    ) {
        let bind_group = self.bind(device, uniform, source);

        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some(label),
            color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                view: target,
                depth_slice: None,
                resolve_target: None,
                ops: wgpu::Operations {
                    load: wgpu::LoadOp::Load,
                    store: wgpu::StoreOp::Store,
                },
            })],
            depth_stencil_attachment: None,
            timestamp_writes: None,
            occlusion_query_set: None,
        });

        pass.set_pipeline(pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.set_viewport(0.0, 0.0, region[0], region[1], 0.0, 1.0);
        pass.set_scissor_rect(0, 0, region[0] as u32, region[1] as u32);
        pass.draw(0..6, 0..1);
    }

    fn bind(
        &self,
        device: &wgpu::Device,
        uniform: &[u8],
        texture: &wgpu::TextureView,
    ) -> wgpu::BindGroup {
        let buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("iced_wgpu.group.uniform"),
            size: uniform.len() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: true,
        });

        buffer
            .slice(..)
            .get_mapped_range_mut()
            .copy_from_slice(uniform);
        buffer.unmap();

        device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("iced_wgpu.group.bind_group"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&self.sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: buffer.as_entire_binding(),
                },
                wgpu::BindGroupEntry {
                    binding: 2,
                    resource: wgpu::BindingResource::TextureView(texture),
                },
            ],
        })
    }
}

fn rect_array(rect: Rectangle) -> [f32; 4] {
    [rect.x, rect.y, rect.width, rect.height]
}

fn create_pipeline(
    device: &wgpu::Device,
    label: &'static str,
    layout: &wgpu::PipelineLayout,
    shader: &wgpu::ShaderModule,
    fragment: &'static str,
    format: wgpu::TextureFormat,
    blend: Option<wgpu::BlendState>,
) -> wgpu::RenderPipeline {
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some(label),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some(fragment),
            targets: &[Some(wgpu::ColorTargetState {
                format,
                blend,
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Cw,
            ..wgpu::PrimitiveState::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState::default(),
        multiview: None,
        cache: None,
    })
}
