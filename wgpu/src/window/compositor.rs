//! Connect a window with a renderer.
use crate::core::Color;
use crate::graphics::color;
use crate::graphics::compositor;
use crate::graphics::error;
use crate::graphics::{self, Shell, Viewport};
use crate::settings::{self, Settings};
use crate::{Engine, Renderer};

/// A window surface managed by the `wgpu` [`Compositor`].
pub struct Surface {
    raw: wgpu::Surface<'static>,
    #[cfg(target_os = "macos")]
    metal: Option<super::metal::MetalSurface>,
}

/// Triple-buffered swapchain latency used across platforms.
const MAXIMUM_FRAME_LATENCY: u32 = 2;

/// A window graphics backend for iced powered by `wgpu`.
pub struct Compositor {
    instance: wgpu::Instance,
    adapter: wgpu::Adapter,
    format: wgpu::TextureFormat,
    alpha_mode: wgpu::CompositeAlphaMode,
    engine: Engine,
    settings: Settings,
}

/// A compositor error.
#[derive(Debug, Clone, thiserror::Error)]
pub enum Error {
    /// The surface creation failed.
    #[error("the surface creation failed: {0}")]
    SurfaceCreationFailed(#[from] wgpu::CreateSurfaceError),
    /// The surface is not compatible.
    #[error("the surface is not compatible")]
    IncompatibleSurface,
    /// No adapter was found for the options requested.
    #[error("no adapter was found for the options requested: {0:?}")]
    NoAdapterFound(String),
    /// No device request succeeded.
    #[error("no device request succeeded: {0:?}")]
    RequestDeviceFailed(Vec<(wgpu::Limits, wgpu::RequestDeviceError)>),
}

impl From<Error> for graphics::Error {
    fn from(error: Error) -> Self {
        Self::GraphicsAdapterNotFound {
            backend: "wgpu",
            reason: error::Reason::RequestFailed(error.to_string()),
        }
    }
}

impl Compositor {
    /// Requests a new [`Compositor`] with the given [`Settings`].
    ///
    /// Returns `None` if no compatible graphics adapter could be found.
    pub async fn request<W: compositor::Window>(
        settings: Settings,
        compatible_window: Option<W>,
        shell: Shell,
    ) -> Result<Self, Error> {
        // On Windows DX12, prefer a DirectComposition visual swapchain so DWM
        // presents the backbuffer at 1:1 physical pixels anchored to the
        // top-left corner instead of stretching stale frames via
        // `DXGI_SCALING_STRETCH` on an HWND swapchain. Honour
        // `WGPU_DX12_PRESENTATION_SYSTEM` so tooling like RenderDoc can still
        // select `hwnd`.
        #[cfg(target_os = "windows")]
        let backend_options = wgpu::BackendOptions {
            dx12: wgpu::Dx12BackendOptions {
                presentation_system:
                    wgpu::wgt::Dx12SwapchainKind::DxgiFromVisual.with_env(),
                ..wgpu::Dx12BackendOptions::from_env_or_default()
            },
            ..wgpu::BackendOptions::from_env_or_default()
        };
        #[cfg(not(target_os = "windows"))]
        let backend_options = wgpu::BackendOptions::from_env_or_default();

        let instance = wgpu::util::new_instance_with_webgpu_detection(
            &wgpu::InstanceDescriptor {
                backends: settings.backends,
                flags: if cfg!(feature = "strict-assertions") {
                    wgpu::InstanceFlags::debugging()
                } else {
                    wgpu::InstanceFlags::empty()
                },
                backend_options,
                ..Default::default()
            },
        )
        .await;

        log::info!("{settings:#?}");

        #[cfg(not(target_arch = "wasm32"))]
        if log::max_level() >= log::LevelFilter::Info {
            let available_adapters: Vec<_> = instance
                .enumerate_adapters(settings.backends)
                .iter()
                .map(wgpu::Adapter::get_info)
                .collect();
            log::info!("Available adapters: {available_adapters:#?}");
        }

        #[allow(unsafe_code)]
        let compatible_surface = compatible_window
            .and_then(|window| instance.create_surface(window).ok());

        let adapter_options = wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::from_env()
                .unwrap_or(wgpu::PowerPreference::HighPerformance),
            compatible_surface: compatible_surface.as_ref(),
            force_fallback_adapter: false,
        };

        let adapter =
            instance.request_adapter(&adapter_options).await.map_err(
                |_error| Error::NoAdapterFound(format!("{adapter_options:?}")),
            )?;

        log::info!("Selected: {:#?}", adapter.get_info());

        let (format, alpha_mode) = compatible_surface
            .as_ref()
            .and_then(|surface| {
                let capabilities = surface.get_capabilities(&adapter);

                let formats = capabilities.formats.iter().copied();

                log::info!("Available formats: {formats:#?}");

                let mut formats = formats.filter(|format| {
                    format.required_features() == wgpu::Features::empty()
                });

                let format = if color::GAMMA_CORRECTION {
                    formats.find(wgpu::TextureFormat::is_srgb)
                } else {
                    formats.find(|format| !wgpu::TextureFormat::is_srgb(format))
                };

                let format = format.or_else(|| {
                    log::warn!("No format found!");

                    capabilities.formats.first().copied()
                });

                let alpha_modes = capabilities.alpha_modes;

                log::info!("Available alpha modes: {alpha_modes:#?}");

                // `CreateSwapChainForComposition` (used by DX12
                // `DxgiFromVisual`) rejects `DXGI_ALPHA_MODE_STRAIGHT`
                // (`PostMultiplied`); prefer `PreMultiplied` there.
                let is_dx12 = adapter.get_info().backend == wgpu::Backend::Dx12;

                let preferred_alpha = if !is_dx12
                    && alpha_modes
                        .contains(&wgpu::CompositeAlphaMode::PostMultiplied)
                {
                    wgpu::CompositeAlphaMode::PostMultiplied
                } else if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::PreMultiplied)
                {
                    wgpu::CompositeAlphaMode::PreMultiplied
                } else if alpha_modes
                    .contains(&wgpu::CompositeAlphaMode::Opaque)
                {
                    wgpu::CompositeAlphaMode::Opaque
                } else {
                    wgpu::CompositeAlphaMode::Auto
                };

                format.zip(Some(preferred_alpha))
            })
            .ok_or(Error::IncompatibleSurface)?;

        log::info!(
            "Selected format: {format:?} with alpha mode: {alpha_mode:?}"
        );

        #[cfg(target_arch = "wasm32")]
        let limits = [wgpu::Limits::downlevel_webgl2_defaults()
            .using_resolution(adapter.limits())];

        #[cfg(not(target_arch = "wasm32"))]
        let limits =
            [wgpu::Limits::default(), wgpu::Limits::downlevel_defaults()];

        let limits = limits.into_iter().map(|limits| wgpu::Limits {
            max_bind_groups: 2,
            max_non_sampler_bindings: 2048,
            ..limits
        });

        let mut errors = Vec::new();

        for required_limits in limits {
            let result = adapter
                .request_device(&wgpu::DeviceDescriptor {
                    label: Some(
                        "iced_wgpu::window::compositor device descriptor",
                    ),
                    required_features: wgpu::Features::empty(),
                    required_limits: required_limits.clone(),
                    memory_hints: wgpu::MemoryHints::MemoryUsage,
                    trace: wgpu::Trace::Off,
                    experimental_features: wgpu::ExperimentalFeatures::disabled(
                    ),
                })
                .await;

            match result {
                Ok((device, queue)) => {
                    let engine = Engine::new(
                        &adapter,
                        device,
                        queue,
                        format,
                        settings.antialiasing,
                        shell,
                    );

                    return Ok(Compositor {
                        instance,
                        adapter,
                        format,
                        alpha_mode,
                        engine,
                        settings,
                    });
                }
                Err(error) => {
                    errors.push((required_limits, error));
                }
            }
        }

        Err(Error::RequestDeviceFailed(errors))
    }
}

/// Creates a [`Compositor`] with the given [`Settings`] and window.
pub async fn new<W: compositor::Window>(
    settings: Settings,
    compatible_window: W,
    shell: Shell,
) -> Result<Compositor, Error> {
    Compositor::request(settings, Some(compatible_window), shell).await
}

/// Presents the given primitives with the given [`Compositor`].
pub fn present(
    renderer: &mut Renderer,
    surface: &mut wgpu::Surface<'static>,
    viewport: &Viewport,
    background_color: Color,
    on_pre_present: impl FnOnce(),
) -> Result<(), compositor::SurfaceError> {
    match surface.get_current_texture() {
        Ok(frame) if !frame.suboptimal => {
            let view = &frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let _submission = renderer.present(
                Some(background_color),
                frame.texture.format(),
                view,
                viewport,
            );

            // Present the frame
            on_pre_present();
            frame.present();

            Ok(())
        }
        Ok(stale) => {
            drop(stale);
            Err(compositor::SurfaceError::Outdated)
        }
        Err(error) => Err(map_surface_error(error)),
    }
}

fn map_surface_error(error: wgpu::SurfaceError) -> compositor::SurfaceError {
    match error {
        wgpu::SurfaceError::Timeout => compositor::SurfaceError::Timeout,
        wgpu::SurfaceError::Outdated => compositor::SurfaceError::Outdated,
        wgpu::SurfaceError::Lost => compositor::SurfaceError::Lost,
        wgpu::SurfaceError::OutOfMemory => {
            compositor::SurfaceError::OutOfMemory
        }
        wgpu::SurfaceError::Other => compositor::SurfaceError::Other,
    }
}

impl graphics::Compositor for Compositor {
    type Renderer = Renderer;
    type Surface = Surface;

    async fn with_backend(
        settings: graphics::Settings,
        _display: impl compositor::Display,
        compatible_window: impl compositor::Window,
        shell: Shell,
        backend: Option<&str>,
    ) -> Result<Self, graphics::Error> {
        match backend {
            None | Some("wgpu") => {
                let mut settings = Settings::from(settings);

                if let Some(backends) = wgpu::Backends::from_env() {
                    settings.backends = backends;
                }

                if let Some(present_mode) = settings::present_mode_from_env() {
                    settings.present_mode = present_mode;
                }

                Ok(new(settings, compatible_window, shell).await?)
            }
            Some(backend) => Err(graphics::Error::GraphicsAdapterNotFound {
                backend: "wgpu",
                reason: error::Reason::DidNotMatch {
                    preferred_backend: backend.to_owned(),
                },
            }),
        }
    }

    fn create_renderer(&self) -> Self::Renderer {
        Renderer::new(
            self.engine.clone(),
            self.settings.default_font,
            self.settings.default_text_size,
        )
    }

    fn create_surface<W: compositor::Window>(
        &mut self,
        window: W,
        width: u32,
        height: u32,
    ) -> Self::Surface {
        #[cfg(target_os = "macos")]
        let ns_view = super::metal::MetalSurface::view_ptr(&window);

        let raw = self
            .instance
            .create_surface(window)
            .expect("Create surface");

        #[cfg(target_os = "macos")]
        let metal = ns_view.and_then(|ns_view| {
            // SAFETY: `raw` now owns the window, so `ns_view` is live and
            // `create_surface` has just attached its `CAMetalLayer`.
            #[allow(unsafe_code)]
            unsafe {
                super::metal::MetalSurface::from_view(ns_view, width, height)
            }
        });

        let mut surface = Surface {
            raw,
            #[cfg(target_os = "macos")]
            metal,
        };

        if width > 0 && height > 0 {
            self.configure_surface(&mut surface, width, height);
        }

        surface
    }

    fn configure_surface(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(metal) = &mut surface.metal {
            if metal.is_resizing() {
                // During a macOS live resize we present directly against the
                // `CAMetalLayer` with `presentsWithTransaction = YES`. Calling
                // `wgpu::Surface::configure` here would overwrite that flag
                // back to `NO` on `wgpu-hal 27`.
                metal.set_drawable_size(width, height);
                return;
            }
            metal.set_drawable_size(width, height);
        }

        surface.raw.configure(
            &self.engine.device,
            &wgpu::SurfaceConfiguration {
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                format: self.format,
                present_mode: self.settings.present_mode,
                width,
                height,
                alpha_mode: self.alpha_mode,
                view_formats: vec![],
                desired_maximum_frame_latency: MAXIMUM_FRAME_LATENCY,
            },
        );
    }

    fn set_resizing(
        &mut self,
        surface: &mut Self::Surface,
        width: u32,
        height: u32,
        resizing: bool,
    ) {
        #[cfg(target_os = "macos")]
        if let Some(metal) = &mut surface.metal {
            let changed = metal.set_resizing(width, height, resizing);

            // When leaving a live resize, re-sync `wgpu`'s cached surface
            // extent with the final window size once.
            if changed && !resizing && width > 0 && height > 0 {
                self.configure_surface(surface, width, height);
            }
        }

        #[cfg(not(target_os = "macos"))]
        let _ = (surface, width, height, resizing);
    }

    fn information(&self) -> compositor::Information {
        let information = self.adapter.get_info();

        compositor::Information {
            adapter: information.name,
            backend: format!("{:?}", information.backend),
        }
    }

    fn present(
        &mut self,
        renderer: &mut Self::Renderer,
        surface: &mut Self::Surface,
        viewport: &Viewport,
        background_color: Color,
        on_pre_present: impl FnOnce(),
    ) -> Result<(), compositor::SurfaceError> {
        #[cfg(target_os = "macos")]
        if let Some(metal) = &mut surface.metal
            && metal.is_resizing()
        {
            return metal.present_with_transaction(
                &self.engine,
                self.format,
                renderer,
                viewport,
                background_color,
                on_pre_present,
            );
        }

        // Acquire the swapchain texture; if the backend reports `suboptimal`
        // (common on Vulkan X11/Wayland mid-resize when the surface extent has
        // moved ahead of the swapchain), drop the stale frame without
        // presenting, reconfigure once, and retry so the compositor never
        // stretches a mismatched buffer.
        let frame = match surface.raw.get_current_texture() {
            Ok(frame) if !frame.suboptimal => frame,
            Ok(stale) => {
                drop(stale);
                let size = viewport.physical_size();
                if size.width == 0 || size.height == 0 {
                    return Ok(());
                }
                self.configure_surface(surface, size.width, size.height);
                match surface.raw.get_current_texture() {
                    Ok(frame) if !frame.suboptimal => frame,
                    Ok(still_stale) => {
                        drop(still_stale);
                        return Err(compositor::SurfaceError::Outdated);
                    }
                    Err(error) => return Err(map_surface_error(error)),
                }
            }
            Err(error) => return Err(map_surface_error(error)),
        };

        let view = frame
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());

        let _submission = renderer.present(
            Some(background_color),
            frame.texture.format(),
            &view,
            viewport,
        );

        on_pre_present();
        frame.present();

        Ok(())
    }

    fn screenshot(
        &mut self,
        renderer: &mut Self::Renderer,
        viewport: &Viewport,
        background_color: Color,
    ) -> Vec<u8> {
        renderer.screenshot(viewport, background_color)
    }
}
