# Conic's patch on top of iced

`master` is tag `0.14.0` of `iced-rs/iced` plus Conic's patches: **groups**,
which give a subtree an opacity, a rounded clip and a blurred backdrop,
**resize presentation across macOS, Windows, and Linux**, and **the fork additions the launcher's design
system needs**, from generic animated/opacity/transform/position/deadline
widgets to a cubic-bezier solver and a button that reports the arrow cursor and
centres its content.

## What the patch adds

- `iced_core::renderer::Group` — `opacity`, `border_radius`, `backdrop_blur`,
  `transform` — and `Renderer::start_group` / `end_group` / `with_group` /
  `with_opacity` on top of the existing layer methods. `Transformation::rotate`
  and a group transform let the wgpu compositor rotate and place a flattened
  subtree as one picture.
- `iced_graphics::layer`: `LayerGroup`, `GroupPlan`, `Stack::push_group` /
  `pop_group` / `groups` / `has_groups` / `group_plan`. A group takes a
  contiguous run of layers; `merge` never merges across group boundaries.
  `Stack::push_clip` intersects a nested layer's bounds with its parent's, so an
  inner `with_layer` cannot draw outside the clip around it.
- `iced_wgpu`: `group.rs` (`Pipeline`), `shader/fullscreen.wgsl`,
  `shader/group.wgsl`, `shader/blur.wgsl`, `Renderer::render_with_groups`, and
  the textures groups are drawn into (`Targets`).
- `iced_renderer::fallback`: forwards `start_group` / `end_group`.
- `iced_core::animation::cubic_bezier` — solves a unit cubic Bézier curve for
  its `y` at time fraction `x`.
- `iced_widget::animate` (`Animate`), `deadline` (`Deadline`), `faded` (`Faded`),
  `position` (`Position`) and `scaled` (`Scaled`): generic wrappers for animated
  opacity/translation/scale, hover-paused deadlines, renderer-group opacity and
  rounded clipping, offset placement, and centered scaling. All are exported at
  the `iced_widget` root.
- `iced_widget::button`: keeps the arrow cursor on hover and centres its
  content inside the padded box.
- `iced_widget::scrollable`: follows the launcher's `ScrollView` design:
  line-based wheel input (`ScrollDelta::Lines`) accumulates into a target and
  eases towards it by Lenis' frame-time-scaled lerp (`0.16` per 60Hz frame),
  while precise deltas (`ScrollDelta::Pixels`, trackpad and momentum) move the
  offset directly and drop a glide in flight. A wheel is always consumed over
  the viewport, even when nothing overflows. A horizontal scrollable reads the
  larger of the two axes so a vertical wheel turns it. Scrollbars accept
  along-axis insets, a cross-axis inset, a hover thickness, a minimum thumb
  length and a press scale, with 160ms hover and 120ms press animations.
- `iced_widget::operation::scroll_to_animated`: eases a `Scrollable` towards
  the given offset instead of jumping (the smooth scroll-to path).
- `iced_graphics::text`: `FontSystem::load_font` registers `fontdb` entries for
  each CSS weight stop covered by a variable font's `wght` axis, and promotes
  non-default weights of those variable families to `Shaping::Advanced` so
  `cosmic-text` matches the family instead of falling back and applies varied
  glyph advances. On Unix (Linux/BSD), `font_system()` also registers CSS
  weight stops on system variable fonts and static fallback families and uses
  an extended `UnixFallback` list (covering common CJK families and full-width
  punctuation) so CJK shaping hits preset fallbacks directly instead of
  scanning every system face.
- `iced_graphics::text::rasterizer` & `iced_wgpu::text` / `iced_tiny_skia::text`:
  monochrome glyphs are rasterized through each platform's native scaler
  (CoreText + CoreGraphics font smoothing on macOS, DirectWrite on Windows,
  dynamically loaded FreeType on Linux) with `swash` retained for color glyphs
  and fallback; `iced_wgpu` inlines its text atlas/shader pipeline to apply
  Skia-equivalent luminance-aware mask gamma and contrast correction in
  `shader/text.wgsl`.
- `iced::single_instance` (in `iced_winit`): claims a platform single-instance
  role from an application id — a D-Bus well-known name on Linux, a UDS socket
  on macOS, a named mutex and hidden message window on Windows — and hands
  later launches' command lines to the primary through
  `SingleInstance::next_launch`.
- `iced_core::mouse::Event::PinchGesture` / `PinchPhase` (forwarded from
  `winit::event::WindowEvent::PinchGesture` in `iced_winit`): delivers trackpad
  magnification gestures to widgets.
- Frame pacing & swapchain (`iced_winit`, `iced_wgpu`):
  triple-buffered swapchain (`desired_maximum_frame_latency = 2`) with
  `AutoVsync` (`displaySyncEnabled = YES` on Metal) and a macOS 14+
  `CADisplayLink` redraw pacer (`window/display_link.rs`, with a short idle
  grace window) so ProMotion displays stay locked to hardware vblank at full
  refresh rate without scanout jitter or `nextDrawable` stalls.
- Renderer & widget hot paths (`iced_wgpu`, `iced_widget`, `iced_graphics`):
  persistent dynamic-offset uniform pool and cached target bind groups in
  `group.rs`, keeping parent render passes open across group closes; GPU-side
  `copy_texture_to_texture` text atlas growth (`1024` initial mask size) and
  physical-pixel text-origin snapping; `Animate` redraw-anchored clocks and
  GPU group transforms when fading; `Scrollable::on_scroll_maybe` (with
  unconditional redraw requests when the viewport offset moves) and
  `MouseArea::capture_scroll` / `capture_press` to avoid redundant view
  rebuilds.

Renderer backends that do not implement the new methods (tiny-skia) ignore
groups and draw their contents as if the group were not there.

## Why the generic wrappers live in the fork

`Animate`, `Deadline`, `Faded`, `Position` and `Scaled` contain no launcher
tokens or design policy: their timing, opacity, transform and anchoring are
configured by the caller, and they forward the rest of the widget protocol so
hit-testing and focus keep working. That makes them generic iced capabilities,
so they live in `iced_widget` and the launcher uses them directly through
`iced::widget` instead of maintaining application-side wrappers. The
launcher-specific compositions — reveal and slide-in overlays, text-width
wrapping and the CSS ease motion token — stay under `app/src/graphics`.
`cubic_bezier` lives in `iced_core::animation` so the fork's `Animate` default
curve and the launcher's motion token share one solver.

## Single instance

The single-instance guard is a generic iced capability rather than a launcher
dependency: the application id is passed to `try_acquire`, so nothing in the
fork names the launcher, and the launcher uses it through
`iced::single_instance`. A backend failure that is not contention logs and lets
the launch continue, so an application still starts on a machine where the
session bus or socket is unavailable. Reports arrive on whichever thread the
backend uses, so UI work has to hop to the event loop.

## The button cursor and centring

The launcher's house rule leaves the arrow cursor over every button, and its
buttons centre their content; iced's button switches to
`mouse::Interaction::Pointer` on hover and parks its content at the padding
box's top-left corner. Both are behavioural, not cosmetic, so the fork changes
`widget/src/button.rs` directly instead of wrapping every button in the
launcher: hover always reports `mouse::Interaction::default()`, and the layout
resolves the inner box to fill its limits before aligning the content centre.

## Why a group, and not a per-primitive alpha

Fading each primitive on its own is wrong where a group's children overlap: a
background and a label at group opacity 0.5 must composite first and fade as
one picture (`(label over background) * 0.5`), not be faded separately
(`label * 0.25 over background * 0.5`, which leaves 62.5% of the group
showing). A group is therefore drawn into a texture of its own and put back
once, with a single quad that applies the opacity, the rounded-rect mask and
(for a blurred backdrop) the blur result underneath the content.

A blurred backdrop cannot be read from the render target while drawing into
it, so a frame that contains one is rendered into an offscreen scene texture
first and blitted to the frame at the end. Frames without a blurred backdrop
draw straight to the frame as before.

## Limits worth knowing

- The textures a group draws into are full-viewport, one per nesting depth,
  and are kept between frames. On a large window that is a few megabytes per
  depth of nesting.
- A backdrop blur copies what is in the scene texture (everything drawn below
  the group). Inside another group — whose contents are in its own texture,
  not the scene — it therefore blurs the scene, not the group's contents.
- The blur is a separable Gaussian of the given standard deviation,
  captured at 1/2, 1/4 or 1/8 scale depending on its radius, into a padded
  region so the edges of the group read real pixels.
- Adjacent sibling groups are not batched into one texture; each group costs
  one texture pass.

## Checking it

`cargo test -p iced_wgpu --test group` renders scenes headless and reads the
pixels back: overlapping children do not bleed through a fade, nested groups
multiply, an opaque group draws as if it were not there, corners are cut, and
a backdrop is blurred under its group. Without a `wgpu` adapter the tests skip
themselves.

## Resize presentation (macOS, Windows, and Linux)

Interactive window resizing previously stretched or lagged behind the window
frame on each platform for platform-specific reasons:

- **macOS (AppKit + Metal)**: `CAMetalLayer` presents asynchronously by default
  and stretches stale frames (`kCAGravityResize`) when bounds change ahead of a
  frame. `iced_winit` now observes AppKit's exact
  `NSWindowWillStartLiveResizeNotification` /
  `NSWindowDidEndLiveResizeNotification` per window (`window/live_resize.rs`)
  rather than guessing from `Resized`/`Moved` + a 250ms timer, so pure window
  moves never toggle transactional presentation and pauses mid-drag never
  reconfigure. `iced_wgpu` owns a per-surface `MetalSurface`
  (`window/metal.rs`) that anchors the root and Metal layers to the visual
  top-left corner (`NSViewLayerContentsPlacement::TopLeft` and
  `isGeometryFlipped`-aware `contentsGravity`) and, while live-resizing, sets
  `CAMetalLayer.presentsWithTransaction = YES` and presents directly through
  `wgpu::Device::create_texture_from_hal` + read-only `queue.as_hal::<Metal>()`
  (zero UB, no `&T -> *mut T` cast, and no redundant surface reconfiguration).
- **Windows (Win32 + DWM + DX12)**: `iced_wgpu` defaults DX12 to
  DirectComposition (`Dx12SwapchainKind::DxgiFromVisual.with_env()`) and selects
  a composition-compatible alpha mode (`PreMultiplied`/`Opaque`, skipping
  `PostMultiplied` which `CreateSwapChainForComposition` rejects), so DWM
  composites the swapchain at 1:1 physical pixels anchored top-left rather than
  stretching it under `DXGI_SCALING_STRETCH`. `iced_winit` also drives a
  synchronous `RedrawRequested` right after `AboutToWait` inside `WM_SIZE` for
  non-zero resizes so Win32's modal resize loop cannot starve `WM_PAINT`.
- **Linux (Wayland & X11 + Vulkan)**: `iced_winit` flushes `AboutToWait`
  immediately after `WindowEvent::Resized` on all native platforms so responsive
  layouts rebuild before `RedrawRequested` draws (avoiding a 1-frame stale
  layout commit on Wayland and X11 as well as macOS `drawRect:`). On X11,
  `window/x11_gravity.rs` sets `bit_gravity = NorthWestGravity` via `x11-dl` so
  the X server keeps existing pixels anchored top-left instead of discarding
  them between `ConfigureNotify` and present. Across all `wgpu` backends,
  `Compositor::present` now checks `SurfaceTexture::suboptimal` and drops,
  reconfigures, and retries once instead of presenting a mismatched-size buffer.
