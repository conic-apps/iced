//! Inlined GPU glyph atlas and renderer (derived from `cryoglyph`), wired to
//! `iced_graphics::text::Rasterizer` and Skia-equivalent `MaskGamma` blending.
use crate::graphics::text::cosmic_text::{
    self, Buffer as CosmicBuffer, CacheKey, Color as CosmicColor, FontSystem,
    SwashContent,
};
use crate::graphics::text::{MaskGamma, Rasterizer};

use bytemuck::{Pod, Zeroable};
use etagere::{Allocation, BucketedAtlasAllocator, size2};
use lru::LruCache;
use rustc_hash::FxHasher;
use std::borrow::Cow;
use std::collections::HashSet;
use std::hash::BuildHasherDefault;
use std::mem;
use std::num::NonZeroU64;
use std::ops::Deref;
use std::sync::{Arc, Mutex};
use wgpu::util::StagingBelt;
use wgpu::{
    BindGroup, BindGroupDescriptor, BindGroupEntry, BindGroupLayout,
    BindGroupLayoutEntry, BindingResource, BindingType, BlendState, Buffer,
    BufferBindingType, BufferDescriptor, BufferUsages, COPY_BUFFER_ALIGNMENT,
    ColorTargetState, ColorWrites, CommandEncoder, DepthStencilState, Device,
    Extent3d, FilterMode, FragmentState, MultisampleState, Origin3d,
    PipelineCompilationOptions, PipelineLayout, PipelineLayoutDescriptor,
    PrimitiveState, PrimitiveTopology, Queue, RenderPass, RenderPipeline,
    RenderPipelineDescriptor, Sampler, SamplerBindingType, SamplerDescriptor,
    ShaderModule, ShaderModuleDescriptor, ShaderSource, ShaderStages,
    TexelCopyBufferLayout, TexelCopyTextureInfo, Texture, TextureAspect,
    TextureDescriptor, TextureDimension, TextureFormat, TextureSampleType,
    TextureUsages, TextureView, TextureViewDescriptor, TextureViewDimension,
    VertexFormat, VertexState,
};

type Hasher = BuildHasherDefault<FxHasher>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ColorMode {
    Accurate,
    Web,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PrepareError {
    AtlasFull,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Resolution {
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TextBounds {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

pub(crate) struct TextArea<'a> {
    pub buffer: &'a CosmicBuffer,
    pub left: f32,
    pub top: f32,
    pub scale: f32,
    pub bounds: TextBounds,
    pub default_color: CosmicColor,
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct Params {
    screen_resolution: [u32; 2],
    mask_gamma: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
struct GlyphToRender {
    pos: [i32; 2],
    dim: [u16; 2],
    uv: [u16; 2],
    color: u32,
    content_type_with_srgb: [u16; 2],
    depth: f32,
}

#[repr(u16)]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum ContentType {
    Color = 0,
    Mask = 1,
}

#[repr(u16)]
#[derive(Debug, Clone, Copy, Eq, PartialEq)]
enum TextColorConversion {
    None = 0,
    ConvertToLinear = 1,
}

#[derive(Debug, Clone, Copy)]
enum GpuCacheStatus {
    InAtlas {
        x: u16,
        y: u16,
        content_type: ContentType,
    },
    SkipRasterization,
}

#[derive(Debug, Clone, Copy)]
struct GlyphDetails {
    width: u16,
    height: u16,
    gpu_cache: GpuCacheStatus,
    atlas_id: Option<etagere::AllocId>,
    top: i16,
    left: i16,
}

#[derive(Debug, Clone)]
pub(crate) struct Cache(Arc<CacheInner>);

#[derive(Debug)]
struct CacheInner {
    sampler: Sampler,
    shader: ShaderModule,
    vertex_buffers: [wgpu::VertexBufferLayout<'static>; 1],
    atlas_layout: BindGroupLayout,
    uniforms_layout: BindGroupLayout,
    pipeline_layout: PipelineLayout,
    cache: Mutex<
        Vec<(
            TextureFormat,
            MultisampleState,
            Option<DepthStencilState>,
            RenderPipeline,
        )>,
    >,
}

impl Cache {
    pub(crate) fn new(device: &Device) -> Self {
        let sampler = device.create_sampler(&SamplerDescriptor {
            label: Some("iced_wgpu.text.sampler"),
            min_filter: FilterMode::Nearest,
            mag_filter: FilterMode::Nearest,
            mipmap_filter: FilterMode::Nearest,
            lod_min_clamp: 0.0,
            lod_max_clamp: 0.0,
            ..Default::default()
        });

        let shader = device.create_shader_module(ShaderModuleDescriptor {
            label: Some("iced_wgpu.text.shader"),
            source: ShaderSource::Wgsl(Cow::Borrowed(include_str!(
                "../shader/text.wgsl"
            ))),
        });

        let vertex_buffer_layout = wgpu::VertexBufferLayout {
            array_stride: mem::size_of::<GlyphToRender>()
                as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Instance,
            attributes: &[
                wgpu::VertexAttribute {
                    format: VertexFormat::Sint32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: VertexFormat::Uint32,
                    offset: mem::size_of::<u32>() as u64 * 2,
                    shader_location: 1,
                },
                wgpu::VertexAttribute {
                    format: VertexFormat::Uint32,
                    offset: mem::size_of::<u32>() as u64 * 3,
                    shader_location: 2,
                },
                wgpu::VertexAttribute {
                    format: VertexFormat::Uint32,
                    offset: mem::size_of::<u32>() as u64 * 4,
                    shader_location: 3,
                },
                wgpu::VertexAttribute {
                    format: VertexFormat::Uint32,
                    offset: mem::size_of::<u32>() as u64 * 5,
                    shader_location: 4,
                },
                wgpu::VertexAttribute {
                    format: VertexFormat::Float32,
                    offset: mem::size_of::<u32>() as u64 * 6,
                    shader_location: 5,
                },
            ],
        };

        let atlas_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[
                    BindGroupLayoutEntry {
                        binding: 0,
                        visibility: ShaderStages::VERTEX
                            | ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            multisampled: false,
                            view_dimension: TextureViewDimension::D2,
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 1,
                        visibility: ShaderStages::VERTEX
                            | ShaderStages::FRAGMENT,
                        ty: BindingType::Texture {
                            multisampled: false,
                            view_dimension: TextureViewDimension::D2,
                            sample_type: TextureSampleType::Float {
                                filterable: true,
                            },
                        },
                        count: None,
                    },
                    BindGroupLayoutEntry {
                        binding: 2,
                        visibility: ShaderStages::FRAGMENT,
                        ty: BindingType::Sampler(SamplerBindingType::Filtering),
                        count: None,
                    },
                ],
                label: Some("iced_wgpu.text.atlas_layout"),
            });

        let uniforms_layout =
            device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                entries: &[BindGroupLayoutEntry {
                    binding: 0,
                    visibility: ShaderStages::VERTEX | ShaderStages::FRAGMENT,
                    ty: BindingType::Buffer {
                        ty: BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: NonZeroU64::new(
                            mem::size_of::<Params>() as u64,
                        ),
                    },
                    count: None,
                }],
                label: Some("iced_wgpu.text.uniforms_layout"),
            });

        let pipeline_layout =
            device.create_pipeline_layout(&PipelineLayoutDescriptor {
                label: Some("iced_wgpu.text.pipeline_layout"),
                bind_group_layouts: &[&atlas_layout, &uniforms_layout],
                push_constant_ranges: &[],
            });

        Self(Arc::new(CacheInner {
            sampler,
            shader,
            vertex_buffers: [vertex_buffer_layout],
            uniforms_layout,
            atlas_layout,
            pipeline_layout,
            cache: Mutex::new(Vec::new()),
        }))
    }

    fn create_atlas_bind_group(
        &self,
        device: &Device,
        color_atlas: &TextureView,
        mask_atlas: &TextureView,
    ) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            layout: &self.0.atlas_layout,
            entries: &[
                BindGroupEntry {
                    binding: 0,
                    resource: BindingResource::TextureView(color_atlas),
                },
                BindGroupEntry {
                    binding: 1,
                    resource: BindingResource::TextureView(mask_atlas),
                },
                BindGroupEntry {
                    binding: 2,
                    resource: BindingResource::Sampler(&self.0.sampler),
                },
            ],
            label: Some("iced_wgpu.text.atlas_bind_group"),
        })
    }

    fn create_uniforms_bind_group(
        &self,
        device: &Device,
        buffer: &Buffer,
    ) -> BindGroup {
        device.create_bind_group(&BindGroupDescriptor {
            layout: &self.0.uniforms_layout,
            entries: &[BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
            label: Some("iced_wgpu.text.uniforms_bind_group"),
        })
    }

    fn get_or_create_pipeline(
        &self,
        device: &Device,
        format: TextureFormat,
        multisample: MultisampleState,
        depth_stencil: Option<DepthStencilState>,
    ) -> RenderPipeline {
        let CacheInner {
            cache,
            pipeline_layout,
            shader,
            vertex_buffers,
            ..
        } = self.0.deref();

        let mut cache = cache.lock().expect("Write pipeline cache");

        cache
            .iter()
            .find(|(fmt, ms, ds, _)| {
                fmt == &format && ms == &multisample && ds == &depth_stencil
            })
            .map(|(_, _, _, p)| p.clone())
            .unwrap_or_else(|| {
                let pipeline =
                    device.create_render_pipeline(&RenderPipelineDescriptor {
                        label: Some("iced_wgpu.text.pipeline"),
                        layout: Some(pipeline_layout),
                        vertex: VertexState {
                            module: shader,
                            entry_point: Some("vs_main"),
                            buffers: vertex_buffers,
                            compilation_options:
                                PipelineCompilationOptions::default(),
                        },
                        fragment: Some(FragmentState {
                            module: shader,
                            entry_point: Some("fs_main"),
                            targets: &[Some(ColorTargetState {
                                format,
                                blend: Some(BlendState::ALPHA_BLENDING),
                                write_mask: ColorWrites::default(),
                            })],
                            compilation_options:
                                PipelineCompilationOptions::default(),
                        }),
                        primitive: PrimitiveState {
                            topology: PrimitiveTopology::TriangleStrip,
                            ..PrimitiveState::default()
                        },
                        depth_stencil: depth_stencil.clone(),
                        multisample,
                        multiview: None,
                        cache: None,
                    });

                cache.push((
                    format,
                    multisample,
                    depth_stencil,
                    pipeline.clone(),
                ));

                pipeline
            })
    }
}

pub(crate) struct Viewport {
    params: Params,
    params_buffer: Buffer,
    bind_group: BindGroup,
}

impl Viewport {
    pub(crate) fn new(device: &Device, cache: &Cache) -> Self {
        let mask_gamma = MaskGamma::platform();
        let params = Params {
            screen_resolution: [0, 0],
            mask_gamma: [mask_gamma.gamma, mask_gamma.contrast],
        };

        let params_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("iced_wgpu.text.params"),
            size: mem::size_of::<Params>() as u64,
            usage: BufferUsages::UNIFORM | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let bind_group =
            cache.create_uniforms_bind_group(device, &params_buffer);

        Self {
            params,
            params_buffer,
            bind_group,
        }
    }

    pub(crate) fn update(&mut self, queue: &Queue, resolution: Resolution) {
        let next = [resolution.width, resolution.height];
        if self.params.screen_resolution != next {
            self.params.screen_resolution = next;
            queue.write_buffer(
                &self.params_buffer,
                0,
                bytemuck::bytes_of(&self.params),
            );
        }
    }

    fn resolution(&self) -> Resolution {
        Resolution {
            width: self.params.screen_resolution[0],
            height: self.params.screen_resolution[1],
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Mask,
    Color { srgb: bool },
}

impl Kind {
    fn num_channels(self) -> usize {
        match self {
            Self::Mask => 1,
            Self::Color { .. } => 4,
        }
    }

    fn texture_format(self) -> TextureFormat {
        match self {
            Self::Mask => TextureFormat::R8Unorm,
            Self::Color { srgb } => {
                if srgb {
                    TextureFormat::Rgba8UnormSrgb
                } else {
                    TextureFormat::Rgba8Unorm
                }
            }
        }
    }
}

struct InnerAtlas {
    kind: Kind,
    texture: Texture,
    texture_view: TextureView,
    packer: BucketedAtlasAllocator,
    size: u32,
    glyph_cache: LruCache<CacheKey, GlyphDetails, Hasher>,
    glyphs_in_use: HashSet<CacheKey, Hasher>,
    max_texture_dimension_2d: u32,
}

impl InnerAtlas {
    const INITIAL_SIZE: u32 = 256;

    fn new(device: &Device, kind: Kind) -> Self {
        let max_texture_dimension_2d = device.limits().max_texture_dimension_2d;
        let size = Self::INITIAL_SIZE.min(max_texture_dimension_2d);
        let packer =
            BucketedAtlasAllocator::new(size2(size as i32, size as i32));

        let texture = device.create_texture(&TextureDescriptor {
            label: Some("iced_wgpu.text.atlas"),
            size: Extent3d {
                width: size,
                height: size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: kind.texture_format(),
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });

        let texture_view =
            texture.create_view(&TextureViewDescriptor::default());

        Self {
            kind,
            texture,
            texture_view,
            packer,
            size,
            glyph_cache: LruCache::unbounded_with_hasher(Hasher::default()),
            glyphs_in_use: HashSet::with_hasher(Hasher::default()),
            max_texture_dimension_2d,
        }
    }

    fn try_allocate(
        &mut self,
        width: usize,
        height: usize,
    ) -> Option<Allocation> {
        let size = size2(width as i32, height as i32);

        loop {
            if let Some(allocation) = self.packer.allocate(size) {
                return Some(allocation);
            }

            let (mut key, mut value) = self.glyph_cache.peek_lru()?;

            while value.atlas_id.is_none() {
                if self.glyphs_in_use.contains(key) {
                    return None;
                }

                let _ = self.glyph_cache.pop_lru();
                (key, value) = self.glyph_cache.peek_lru()?;
            }

            if self.glyphs_in_use.contains(key) {
                return None;
            }

            let (_, value) = self.glyph_cache.pop_lru()?;
            self.packer.deallocate(value.atlas_id?);
        }
    }

    fn num_channels(&self) -> usize {
        self.kind.num_channels()
    }

    fn grow(
        &mut self,
        device: &Device,
        queue: &Queue,
        font_system: &mut FontSystem,
        rasterizer: &mut Rasterizer,
    ) -> bool {
        if self.size >= self.max_texture_dimension_2d {
            return false;
        }

        const GROWTH_FACTOR: u32 = 2;
        let new_size =
            (self.size * GROWTH_FACTOR).min(self.max_texture_dimension_2d);

        self.packer.grow(size2(new_size as i32, new_size as i32));

        self.texture = device.create_texture(&TextureDescriptor {
            label: Some("iced_wgpu.text.atlas"),
            size: Extent3d {
                width: new_size,
                height: new_size,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: TextureDimension::D2,
            format: self.kind.texture_format(),
            usage: TextureUsages::TEXTURE_BINDING | TextureUsages::COPY_DST,
            view_formats: &[],
        });

        for (&cache_key, glyph) in &self.glyph_cache {
            let (x, y) = match glyph.gpu_cache {
                GpuCacheStatus::InAtlas { x, y, .. } => (x, y),
                GpuCacheStatus::SkipRasterization => continue,
            };

            let Some(image) = rasterizer.rasterize(font_system, cache_key)
            else {
                continue;
            };

            let width = image.placement.width as usize;
            let height = image.placement.height as usize;
            if width == 0 || height == 0 {
                continue;
            }

            queue.write_texture(
                TexelCopyTextureInfo {
                    texture: &self.texture,
                    mip_level: 0,
                    origin: Origin3d {
                        x: u32::from(x),
                        y: u32::from(y),
                        z: 0,
                    },
                    aspect: TextureAspect::All,
                },
                &image.data,
                TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(
                        width as u32 * self.kind.num_channels() as u32,
                    ),
                    rows_per_image: None,
                },
                Extent3d {
                    width: width as u32,
                    height: height as u32,
                    depth_or_array_layers: 1,
                },
            );
        }

        self.texture_view =
            self.texture.create_view(&TextureViewDescriptor::default());
        self.size = new_size;

        true
    }

    fn trim(&mut self) {
        self.glyphs_in_use.clear();
    }
}

pub(crate) struct TextAtlas {
    cache: Cache,
    bind_group: BindGroup,
    color_atlas: InnerAtlas,
    mask_atlas: InnerAtlas,
    format: TextureFormat,
    color_mode: ColorMode,
}

impl TextAtlas {
    pub(crate) fn with_color_mode(
        device: &Device,
        cache: &Cache,
        format: TextureFormat,
        color_mode: ColorMode,
    ) -> Self {
        let color_atlas = InnerAtlas::new(
            device,
            Kind::Color {
                srgb: match color_mode {
                    ColorMode::Accurate => true,
                    ColorMode::Web => false,
                },
            },
        );
        let mask_atlas = InnerAtlas::new(device, Kind::Mask);

        let bind_group = cache.create_atlas_bind_group(
            device,
            &color_atlas.texture_view,
            &mask_atlas.texture_view,
        );

        Self {
            cache: cache.clone(),
            bind_group,
            color_atlas,
            mask_atlas,
            format,
            color_mode,
        }
    }

    pub(crate) fn trim(&mut self) {
        self.mask_atlas.trim();
        self.color_atlas.trim();
    }

    fn grow(
        &mut self,
        device: &Device,
        queue: &Queue,
        font_system: &mut FontSystem,
        rasterizer: &mut Rasterizer,
        content_type: ContentType,
    ) -> bool {
        let did_grow = match content_type {
            ContentType::Mask => {
                self.mask_atlas.grow(device, queue, font_system, rasterizer)
            }
            ContentType::Color => {
                self.color_atlas
                    .grow(device, queue, font_system, rasterizer)
            }
        };

        if did_grow {
            self.bind_group = self.cache.create_atlas_bind_group(
                device,
                &self.color_atlas.texture_view,
                &self.mask_atlas.texture_view,
            );
        }

        did_grow
    }

    fn inner_for_content_mut(
        &mut self,
        content_type: ContentType,
    ) -> &mut InnerAtlas {
        match content_type {
            ContentType::Color => &mut self.color_atlas,
            ContentType::Mask => &mut self.mask_atlas,
        }
    }

    fn get_or_create_pipeline(
        &self,
        device: &Device,
        multisample: MultisampleState,
        depth_stencil: Option<DepthStencilState>,
    ) -> RenderPipeline {
        self.cache.get_or_create_pipeline(
            device,
            self.format,
            multisample,
            depth_stencil,
        )
    }
}

pub(crate) struct TextRenderer {
    staging_belt: StagingBelt,
    vertex_buffer: Buffer,
    vertex_buffer_size: u64,
    pipeline: RenderPipeline,
    glyph_vertices: Vec<GlyphToRender>,
    glyphs_to_render: u32,
}

impl TextRenderer {
    pub(crate) fn new(
        atlas: &mut TextAtlas,
        device: &Device,
        multisample: MultisampleState,
        depth_stencil: Option<DepthStencilState>,
    ) -> Self {
        let vertex_buffer_size = next_copy_buffer_size(4096);
        let vertex_buffer = device.create_buffer(&BufferDescriptor {
            label: Some("iced_wgpu.text.vertices"),
            size: vertex_buffer_size,
            usage: BufferUsages::VERTEX | BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        let pipeline =
            atlas.get_or_create_pipeline(device, multisample, depth_stencil);

        Self {
            staging_belt: StagingBelt::new(vertex_buffer_size),
            vertex_buffer,
            vertex_buffer_size,
            pipeline,
            glyph_vertices: Vec::new(),
            glyphs_to_render: 0,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn prepare<'a>(
        &mut self,
        device: &Device,
        queue: &Queue,
        encoder: &mut CommandEncoder,
        font_system: &mut FontSystem,
        atlas: &mut TextAtlas,
        viewport: &Viewport,
        text_areas: impl IntoIterator<Item = TextArea<'a>>,
        rasterizer: &mut Rasterizer,
    ) -> Result<(), PrepareError> {
        self.staging_belt.recall();
        self.glyph_vertices.clear();

        let resolution = viewport.resolution();

        for text_area in text_areas {
            let bounds_min_x = text_area.bounds.left.max(0);
            let bounds_min_y = text_area.bounds.top.max(0);
            let bounds_max_x =
                text_area.bounds.right.min(resolution.width as i32);
            let bounds_max_y =
                text_area.bounds.bottom.min(resolution.height as i32);

            let is_run_visible = |run: &cosmic_text::LayoutRun<'_>| {
                let start_y_physical =
                    (text_area.top + (run.line_top * text_area.scale)) as i32;
                let end_y_physical = start_y_physical
                    + (run.line_height * text_area.scale) as i32;

                start_y_physical <= text_area.bounds.bottom
                    && text_area.bounds.top <= end_y_physical
            };

            let layout_runs = text_area
                .buffer
                .layout_runs()
                .skip_while(|run| !is_run_visible(run))
                .take_while(is_run_visible);

            for run in layout_runs {
                for glyph in run.glyphs {
                    let physical_glyph = glyph.physical(
                        (text_area.left, text_area.top),
                        text_area.scale,
                    );

                    let cache_key = physical_glyph.cache_key;

                    let details = if let Some(details) =
                        atlas.mask_atlas.glyph_cache.get(&cache_key)
                    {
                        let _ =
                            atlas.mask_atlas.glyphs_in_use.insert(cache_key);
                        *details
                    } else if let Some(details) =
                        atlas.color_atlas.glyph_cache.get(&cache_key)
                    {
                        let _ =
                            atlas.color_atlas.glyphs_in_use.insert(cache_key);
                        *details
                    } else {
                        let Some(image) =
                            rasterizer.rasterize(font_system, cache_key)
                        else {
                            continue;
                        };

                        let content_type = match image.content {
                            SwashContent::Color => ContentType::Color,
                            SwashContent::Mask | SwashContent::SubpixelMask => {
                                ContentType::Mask
                            }
                        };

                        let width = image.placement.width as usize;
                        let height = image.placement.height as usize;

                        let (gpu_cache, atlas_id, inner) = if width > 0
                            && height > 0
                        {
                            let mut inner =
                                atlas.inner_for_content_mut(content_type);

                            let allocation = loop {
                                match inner.try_allocate(width, height) {
                                    Some(a) => break a,
                                    None => {
                                        if !atlas.grow(
                                            device,
                                            queue,
                                            font_system,
                                            rasterizer,
                                            content_type,
                                        ) {
                                            return Err(
                                                PrepareError::AtlasFull,
                                            );
                                        }

                                        inner = atlas.inner_for_content_mut(
                                            content_type,
                                        );
                                    }
                                }
                            };

                            let atlas_min = allocation.rectangle.min;

                            queue.write_texture(
                                TexelCopyTextureInfo {
                                    texture: &inner.texture,
                                    mip_level: 0,
                                    origin: Origin3d {
                                        x: atlas_min.x as u32,
                                        y: atlas_min.y as u32,
                                        z: 0,
                                    },
                                    aspect: TextureAspect::All,
                                },
                                &image.data,
                                TexelCopyBufferLayout {
                                    offset: 0,
                                    bytes_per_row: Some(
                                        width as u32
                                            * inner.num_channels() as u32,
                                    ),
                                    rows_per_image: None,
                                },
                                Extent3d {
                                    width: width as u32,
                                    height: height as u32,
                                    depth_or_array_layers: 1,
                                },
                            );

                            (
                                GpuCacheStatus::InAtlas {
                                    x: atlas_min.x as u16,
                                    y: atlas_min.y as u16,
                                    content_type,
                                },
                                Some(allocation.id),
                                inner,
                            )
                        } else {
                            (
                                GpuCacheStatus::SkipRasterization,
                                None,
                                &mut atlas.color_atlas,
                            )
                        };

                        let _ = inner.glyphs_in_use.insert(cache_key);
                        *inner.glyph_cache.get_or_insert(cache_key, || {
                            GlyphDetails {
                                width: image.placement.width as u16,
                                height: image.placement.height as u16,
                                gpu_cache,
                                atlas_id,
                                top: image.placement.top as i16,
                                left: image.placement.left as i16,
                            }
                        })
                    };

                    let mut x = physical_glyph.x + i32::from(details.left);
                    let mut y = (run.line_y * text_area.scale).round() as i32
                        + physical_glyph.y
                        - i32::from(details.top);

                    let (mut atlas_x, mut atlas_y, content_type) =
                        match details.gpu_cache {
                            GpuCacheStatus::InAtlas { x, y, content_type } => {
                                (x, y, content_type)
                            }
                            GpuCacheStatus::SkipRasterization => continue,
                        };

                    let mut width = i32::from(details.width);
                    let mut height = i32::from(details.height);

                    let max_x = x + width;
                    if x > bounds_max_x || max_x < bounds_min_x {
                        continue;
                    }

                    let max_y = y + height;
                    if y > bounds_max_y || max_y < bounds_min_y {
                        continue;
                    }

                    if x < bounds_min_x {
                        let right_shift = bounds_min_x - x;
                        x = bounds_min_x;
                        width = max_x - bounds_min_x;
                        atlas_x += right_shift as u16;
                    }

                    if x + width > bounds_max_x {
                        width = bounds_max_x - x;
                    }

                    if y < bounds_min_y {
                        let bottom_shift = bounds_min_y - y;
                        y = bounds_min_y;
                        height = max_y - bounds_min_y;
                        atlas_y += bottom_shift as u16;
                    }

                    if y + height > bounds_max_y {
                        height = bounds_max_y - y;
                    }

                    if width <= 0 || height <= 0 {
                        continue;
                    }

                    let color =
                        glyph.color_opt.unwrap_or(text_area.default_color);

                    self.glyph_vertices.push(GlyphToRender {
                        pos: [x, y],
                        dim: [width as u16, height as u16],
                        uv: [atlas_x, atlas_y],
                        color: color.0,
                        content_type_with_srgb: [
                            content_type as u16,
                            match atlas.color_mode {
                                ColorMode::Accurate => {
                                    TextColorConversion::ConvertToLinear
                                }
                                ColorMode::Web => TextColorConversion::None,
                            } as u16,
                        ],
                        depth: 0.0,
                    });
                }
            }
        }

        self.glyphs_to_render = self.glyph_vertices.len() as u32;

        if self.glyph_vertices.is_empty() {
            return Ok(());
        }

        let vertices_raw = bytemuck::cast_slice(&self.glyph_vertices);

        if self.vertex_buffer_size >= vertices_raw.len() as u64 {
            self.staging_belt
                .write_buffer(
                    encoder,
                    &self.vertex_buffer,
                    0,
                    NonZeroU64::new(vertices_raw.len() as u64)
                        .expect("Non-empty vertices"),
                    device,
                )
                .copy_from_slice(vertices_raw);
        } else {
            self.vertex_buffer.destroy();

            let (buffer, buffer_size) = create_oversized_buffer(
                device,
                Some("iced_wgpu.text.vertices"),
                vertices_raw,
                BufferUsages::VERTEX | BufferUsages::COPY_DST,
            );

            self.vertex_buffer = buffer;
            self.vertex_buffer_size = buffer_size;

            self.staging_belt.finish();
            self.staging_belt = StagingBelt::new(buffer_size);
        }

        self.staging_belt.finish();

        Ok(())
    }

    pub(crate) fn render(
        &self,
        atlas: &TextAtlas,
        viewport: &Viewport,
        pass: &mut RenderPass<'_>,
    ) {
        if self.glyphs_to_render == 0 {
            return;
        }

        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &atlas.bind_group, &[]);
        pass.set_bind_group(1, &viewport.bind_group, &[]);
        pass.set_vertex_buffer(0, self.vertex_buffer.slice(..));
        pass.draw(0..4, 0..self.glyphs_to_render);
    }
}

fn next_copy_buffer_size(size: u64) -> u64 {
    let align_mask = COPY_BUFFER_ALIGNMENT - 1;
    ((size.next_power_of_two() + align_mask) & !align_mask)
        .max(COPY_BUFFER_ALIGNMENT)
}

fn create_oversized_buffer(
    device: &Device,
    label: Option<&str>,
    contents: &[u8],
    usage: BufferUsages,
) -> (Buffer, u64) {
    let size = next_copy_buffer_size(contents.len() as u64);
    let buffer = device.create_buffer(&BufferDescriptor {
        label,
        size,
        usage,
        mapped_at_creation: true,
    });
    buffer.slice(..).get_mapped_range_mut()[..contents.len()]
        .copy_from_slice(contents);
    buffer.unmap();
    (buffer, size)
}
