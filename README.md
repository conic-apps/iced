# Conic's iced

This repository is the Conic launcher's internal fork of
[iced](https://github.com/iced-rs/iced) 0.14.0. It is checked out as the
`framework/` submodule of the launcher and consumed from source; it is not
published as a crate.

The fork stays as close to upstream as practical. Every change on top of the
0.14.0 tag is recorded in [PATCHES.md](./PATCHES.md). The launcher's own UI
rules, design system and migration notes live in the launcher repository under
`app/src/`; this repository only carries the framework-level changes they need.

## Layout

| Path | Contents |
| --- | --- |
| `src/` | The `iced` crate: entry points (`run`, `application`, `daemon`) and re-exports |
| `core/` | Renderer-agnostic types: layout, input, theme, widget protocol |
| `graphics/` | Backend-agnostic renderer types: layers, text, geometry, caching |
| `renderer/` | Renderer selection and fallback between `wgpu` and `tiny-skia` |
| `runtime/` | User interface, task and window-action runtime |
| `widget/` | Built-in widgets and Conic's generic wrappers (`Animate`, `Scaled`, ...) |
| `wgpu/` | GPU renderer, including Conic's groups, backdrop blur and Metal resize presentation |
| `tiny_skia/` | Software renderer fallback |
| `winit/` | `winit` shell, event loop and single-instance guard |
| `futures/` | Executors, streams and subscriptions |
| `program/`, `debug/`, `devtools/`, `tester/`, `test/`, `selector/`, `highlighter/`, `beacon/` | Supporting crates used by the runtime and tooling |

## Building and testing

Run commands from this directory:

```bash
cargo check --workspace
cargo test --workspace
cargo test -p iced_wgpu --test group
cargo lint                                    # clippy alias from .cargo/config.toml
cargo fmt --all -- --check
```

The launcher enables only the features it uses
(`iced = { path = "framework", ... }` in the launcher's `Cargo.toml`), so a
change here also has to be checked from the launcher.

## Making changes

- Keep the diff against upstream minimal and generic. Widgets and helpers that
  know the launcher's tokens or design policy belong in the launcher's
  `app/src/graphics/`, not here.
- Record any new fork change in [PATCHES.md](./PATCHES.md): what it adds, why it
  cannot live in the launcher, and its limits.
- This fork carries no examples or CI workflows. Build and verify from the
  launcher; upstream's issue tracker, chat and contribution process do not
  apply here.

## License

MIT, the same as upstream. See [LICENSE](./LICENSE). Upstream copyright remains
with the iced authors.
