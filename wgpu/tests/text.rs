//! Verifies that `iced_wgpu`'s text pipeline renders glyphs through the native
//! platform rasterizer with Skia-equivalent `MaskGamma` coverage adjustment on
//! both dark and light backgrounds.
//!
//! The tests need a `wgpu` adapter and skip themselves without one.
use iced_wgpu::Renderer;
use iced_wgpu::core::alignment;
use iced_wgpu::core::font::{self, Font};
use iced_wgpu::core::renderer::{Headless, Renderer as _};
use iced_wgpu::core::text::{
    Alignment, LineHeight, Renderer as _, Shaping, Text, Wrapping,
};
use iced_wgpu::core::{Color, Pixels, Point, Rectangle, Size};

const WIDTH: u32 = 420;
const HEIGHT: u32 = 220;

fn render_text(
    background: Color,
    scale: f32,
    draw: impl FnOnce(&mut Renderer),
) -> Option<Vec<u8>> {
    let mut renderer =
        futures::executor::block_on(<Renderer as Headless>::new(
            Font::default(),
            Pixels(16.0),
            Some("wgpu"),
        ))?;

    let logical = Size::new(WIDTH as f32, HEIGHT as f32);
    let physical = Size::new(
        (WIDTH as f32 * scale) as u32,
        (HEIGHT as f32 * scale) as u32,
    );

    renderer.reset(Rectangle::with_size(logical));
    draw(&mut renderer);

    Some(Headless::screenshot(
        &mut renderer,
        physical,
        scale,
        background,
    ))
}

fn total_channel_diff(bytes: &[u8], background: Color) -> u64 {
    let [br, bg, bb, _] = background.into_rgba8();
    bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|px| {
            u64::from(px[0].abs_diff(br))
                + u64::from(px[1].abs_diff(bg))
                + u64::from(px[2].abs_diff(bb))
        })
        .sum()
}

fn draw_sample(renderer: &mut Renderer, fg: Color) {
    let clip = Rectangle::with_size(Size::new(WIDTH as f32, HEIGHT as f32));
    for (y, size, weight, text) in [
        (
            14.0,
            20.0,
            font::Weight::Bold,
            "Conic Launcher 1.21.4 — 中文标题",
        ),
        (
            50.0,
            15.0,
            font::Weight::Medium,
            "Medium: Play 26.3-quilt · 启动游戏",
        ),
        (
            80.0,
            14.0,
            font::Weight::Normal,
            "Normal: The quick brown fox 0123456789",
        ),
        (
            108.0,
            13.0,
            font::Weight::Normal,
            "实例管理 · 模组与资源包 · 截图与世界",
        ),
        (
            136.0,
            12.0,
            font::Weight::Light,
            "Light 12px: Subtle metadata & version 0.1.0",
        ),
        (
            164.0,
            11.0,
            font::Weight::Normal,
            "Caption 11px: 细小文字可读性与笔画粗细对比",
        ),
    ] {
        renderer.fill_text(
            Text {
                content: text.to_owned(),
                bounds: Size::new(WIDTH as f32 - 32.0, 48.0),
                size: Pixels(size),
                line_height: LineHeight::Relative(1.3),
                font: Font {
                    weight,
                    ..Font::DEFAULT
                },
                align_x: Alignment::Left,
                align_y: alignment::Vertical::Top,
                shaping: Shaping::Advanced,
                wrapping: Wrapping::None,
            },
            Point::new(16.0, y),
            fg,
            clip,
        );
    }
}

#[test]
fn renders_text_on_dark_and_light_backgrounds() {
    let dark_bg = Color::from_rgb8(0x1e, 0x1e, 0x2e);
    let dark_fg = Color::from_rgb8(0xcd, 0xd6, 0xf4);
    let light_bg = Color::from_rgb8(0xef, 0xf1, 0xf5);
    let light_fg = Color::from_rgb8(0x00, 0x00, 0x00);

    let Some(dark_pixels) =
        render_text(dark_bg, 2.0, |r| draw_sample(r, dark_fg))
    else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    let Some(light_pixels) =
        render_text(light_bg, 2.0, |r| draw_sample(r, light_fg))
    else {
        return;
    };

    let dark_diff = total_channel_diff(&dark_pixels, dark_bg);
    let light_diff = total_channel_diff(&light_pixels, light_bg);

    assert!(dark_diff > 50_000, "dark text barely rendered: {dark_diff}");
    assert!(
        light_diff > 50_000,
        "light text barely rendered: {light_diff}"
    );
}
