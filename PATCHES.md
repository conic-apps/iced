# Conic's patch on top of iced

Branch `conic` is tag `0.14.0` of `iced-rs/iced` plus one change: **groups**,
which give a subtree an opacity, a rounded clip and a blurred backdrop.

## What the patch adds

- `iced_core::renderer::Group` — `opacity`, `border_radius`, `backdrop_blur` —
  and `Renderer::start_group` / `end_group` / `with_group` / `with_opacity` on
  top of the existing layer methods.
- `iced_graphics::layer`: `LayerGroup`, `GroupPlan`, `Stack::push_group` /
  `pop_group` / `groups` / `has_groups` / `group_plan`. A group takes a
  contiguous run of layers; `merge` never merges across group boundaries.
- `iced_wgpu`: `group.rs` (`Pipeline`), `shader/fullscreen.wgsl`,
  `shader/group.wgsl`, `shader/blur.wgsl`, `Renderer::render_with_groups`, and
  the textures groups are drawn into (`Targets`).
- `iced_renderer::fallback`: forwards `start_group` / `end_group`.

Renderer backends that do not implement the new methods (tiny-skia) ignore
groups and draw their contents as if the group were not there.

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
