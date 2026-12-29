#![allow(unsafe_code)]

use std::ptr::NonNull;

use metal::foreign_types::ForeignTypeRef as _;
use objc2::Message as _;
use objc2::rc::{Retained, autoreleasepool};
use objc2_app_kit::{NSView, NSViewLayerContentsPlacement};
use objc2_core_foundation::CGSize;
use objc2_quartz_core::{
    CALayer, CAMetalLayer, kCAGravityBottomLeft, kCAGravityTopLeft,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::core::Color;
use crate::graphics::{Viewport, compositor};
use crate::{Engine, Renderer};

/// Per-window Metal layer handle used to keep live resizes synchronized with
/// Core Animation without mutating `wgpu_hal::metal::Surface` behind a shared
/// reference.
pub(super) struct MetalSurface {
    layer: Retained<CAMetalLayer>,
    resizing: bool,
    drawable_size: (u32, u32),
}

impl MetalSurface {
    /// Extracts the raw `NSView` pointer before the window is moved into
    /// `wgpu::Instance::create_surface`.
    pub(super) fn view_ptr(
        window: &impl HasWindowHandle,
    ) -> Option<NonNull<NSView>> {
        let handle = window.window_handle().ok()?;
        let RawWindowHandle::AppKit(appkit) = handle.as_raw() else {
            return None;
        };

        Some(appkit.ns_view.cast())
    }

    /// Attaches to the `CAMetalLayer` created for `ns_view` by `wgpu` and
    /// configures visual top-left gravity so Core Animation never stretches
    /// stale frames when bounds change ahead of a redraw.
    ///
    /// # Safety
    ///
    /// `ns_view` must point to a live `NSView` on the main thread whose
    /// `wgpu::Surface` has just been created.
    pub(super) unsafe fn from_view(
        ns_view: NonNull<NSView>,
        width: u32,
        height: u32,
    ) -> Option<Self> {
        let view = unsafe { ns_view.as_ref() };

        // Anchor the view's backing layer to the visual top-left corner so
        // non-transactional resizes reveal background instead of stretching.
        view.setLayerContentsPlacement(NSViewLayerContentsPlacement::TopLeft);

        let root_layer = view.layer()?;
        set_visual_top_left_gravity(&root_layer);

        let metal_layer = find_metal_layer(&root_layer)?;
        set_visual_top_left_gravity(&metal_layer);

        Some(Self {
            layer: metal_layer,
            resizing: false,
            drawable_size: (width, height),
        })
    }

    pub(super) fn is_resizing(&self) -> bool {
        self.resizing
    }

    pub(super) fn set_drawable_size(&mut self, width: u32, height: u32) {
        if width == 0 || height == 0 || self.drawable_size == (width, height) {
            return;
        }

        self.drawable_size = (width, height);
        self.layer
            .setDrawableSize(CGSize::new(f64::from(width), f64::from(height)));
    }

    pub(super) fn set_resizing(
        &mut self,
        width: u32,
        height: u32,
        resizing: bool,
    ) -> bool {
        let changed = self.resizing != resizing;
        self.resizing = resizing;

        if changed {
            self.layer.setPresentsWithTransaction(resizing);
        }

        if resizing {
            self.set_drawable_size(width, height);
        }

        changed
    }

    /// Presents one frame synchronously inside the active Core Animation
    /// transaction using official `wgpu` HAL interop (`create_texture_from_hal`
    /// + read-only `queue.as_hal::<Metal>()`).
    pub(super) fn present_with_transaction(
        &mut self,
        engine: &Engine,
        format: wgpu::TextureFormat,
        renderer: &mut Renderer,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        let target = viewport.physical_size();
        if target.width == 0 || target.height == 0 {
            return Ok(());
        }

        self.set_drawable_size(target.width, target.height);

        // Acquire the next drawable directly from the `CAMetalLayer` inside an
        // autorelease pool so transient ObjC references do not accumulate
        // across live-resize ticks.
        let layer_ptr =
            Retained::as_ptr(&self.layer) as *mut metal::CAMetalLayer;
        let (drawable, raw_texture) = autoreleasepool(|_| {
            // SAFETY: `self.layer` is a retained `CAMetalLayer` valid for the
            // duration of this call.
            let metal_layer =
                unsafe { metal::MetalLayerRef::from_ptr(layer_ptr) };
            metal_layer.next_drawable().map(|drawable| {
                (drawable.to_owned(), drawable.texture().to_owned())
            })
        })
        .ok_or(compositor::SurfaceError::Timeout)?;

        let drawable_width = raw_texture.width() as u32;
        let drawable_height = raw_texture.height() as u32;
        if drawable_width != target.width || drawable_height != target.height {
            return Err(compositor::SurfaceError::Outdated);
        }

        let hal_texture = unsafe {
            wgpu::hal::metal::Device::texture_from_raw(
                raw_texture,
                format,
                metal::MTLTextureType::D2,
                1,
                1,
                wgpu::hal::CopyExtent {
                    width: target.width,
                    height: target.height,
                    depth: 1,
                },
            )
        };

        let texture = unsafe {
            engine
                .device
                .create_texture_from_hal::<wgpu::hal::api::Metal>(
                    hal_texture,
                    &wgpu::TextureDescriptor {
                        label: Some("iced_wgpu live-resize drawable"),
                        size: wgpu::Extent3d {
                            width: target.width,
                            height: target.height,
                            depth_or_array_layers: 1,
                        },
                        mip_level_count: 1,
                        sample_count: 1,
                        dimension: wgpu::TextureDimension::D2,
                        format,
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        view_formats: &[],
                    },
                )
        };

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let _submission =
            renderer.present(Some(background_color), format, &view, viewport);

        on_pre_present();

        // Commit a marker buffer on the same Metal queue and wait until the GPU
        // schedules all prior rendering work before calling `[drawable present]`
        // on the main thread, as required by `CAMetalLayer.presentsWithTransaction`.
        let presented = unsafe {
            engine
                .queue
                .as_hal::<wgpu::hal::api::Metal>()
                .map(|hal_queue| {
                    let raw_queue = hal_queue.as_raw().lock();
                    autoreleasepool(|_| {
                        let cmd_buffer = raw_queue.new_command_buffer();
                        cmd_buffer.set_label("(iced) Present With Transaction");
                        cmd_buffer.commit();
                        cmd_buffer.wait_until_scheduled();
                        drawable.present();
                    });
                })
                .is_some()
        };

        if presented {
            Ok(())
        } else {
            Err(compositor::SurfaceError::Other)
        }
    }
}

fn set_visual_top_left_gravity(layer: &CALayer) {
    // On macOS Core Animation, `kCAGravityTopLeft` maps to `(minX, maxY)`.
    // When a layer's geometry is flipped (Y increasing downward, as with
    // `WinitView::isFlipped`), `(minX, minY)` — `kCAGravityBottomLeft` — is the
    // visual top-left corner.
    let gravity = if layer.isGeometryFlipped() {
        unsafe { kCAGravityBottomLeft }
    } else {
        unsafe { kCAGravityTopLeft }
    };
    layer.setContentsGravity(gravity);
}

fn find_metal_layer(root: &CALayer) -> Option<Retained<CAMetalLayer>> {
    if let Ok(metal) = root.retain().downcast::<CAMetalLayer>() {
        return Some(metal);
    }

    let sublayers = unsafe { root.sublayers() }?;
    // `wgpu-hal` appends its `WgpuObserverLayer` (a `CAMetalLayer` subclass) as
    // a sublayer of the view's root layer.
    sublayers
        .iter()
        .filter_map(|layer| layer.downcast::<CAMetalLayer>().ok())
        .last()
}
