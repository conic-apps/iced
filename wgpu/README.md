# `iced_wgpu`

The [`wgpu`](https://github.com/gfx-rs/wgpu) renderer for iced and the default
renderer on native platforms. It carries Conic's renderer patches: renderer
groups with rounded clipping and backdrop blur, and the Metal resize
presentation. See [../PATCHES.md](../PATCHES.md) for their behaviour and
limits.

Part of Conic's iced fork; see [../README.md](../README.md).
