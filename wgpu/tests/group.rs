//! Checks that a group is composited as one picture: faded as a whole once its
//! contents are flattened, cut to its rounded corners, and over a blurred
//! backdrop.
//!
//! The tests need a `wgpu` adapter and skip themselves without one.
use iced_wgpu::Renderer;
use iced_wgpu::core::renderer::{Group, Headless, Quad, Renderer as _};
use iced_wgpu::core::{
    Background, Border, Color, Font, Pixels, Rectangle, Shadow, Size,
    Transformation,
};

const SIZE: u32 = 100;

const RED: Color = Color::from_rgb(1.0, 0.0, 0.0);
const GREEN: Color = Color::from_rgb(0.0, 1.0, 0.0);
const BLUE: Color = Color::from_rgb(0.0, 0.0, 1.0);

fn quad(x: f32, y: f32, width: f32, height: f32) -> Quad {
    Quad {
        bounds: Rectangle {
            x,
            y,
            width,
            height,
        },
        border: Border::default(),
        shadow: Shadow::default(),
        snap: true,
    }
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Rectangle {
    Rectangle {
        x,
        y,
        width,
        height,
    }
}

/// Renders `f` on a black background and returns the RGBA pixels, or `None`
/// when there is no adapter to render with.
fn render(f: impl FnOnce(&mut Renderer)) -> Option<Vec<u8>> {
    let mut renderer =
        futures::executor::block_on(<Renderer as Headless>::new(
            Font::default(),
            Pixels(16.0),
            Some("wgpu"),
        ))?;

    let size = Size::new(SIZE, SIZE);

    renderer.reset(Rectangle::with_size(Size::new(SIZE as f32, SIZE as f32)));
    f(&mut renderer);

    Some(Headless::screenshot(&mut renderer, size, 1.0, Color::BLACK))
}

fn rgb(bytes: &[u8], x: u32, y: u32) -> (u8, u8, u8) {
    let i = ((y * SIZE + x) * 4) as usize;
    (bytes[i], bytes[i + 1], bytes[i + 2])
}

#[test]
fn a_faded_group_flattens_what_it_holds() {
    let Some(bytes) = render(|renderer| {
        renderer.with_opacity(rect(10.0, 10.0, 80.0, 80.0), 0.5, |renderer| {
            renderer.fill_quad(
                quad(10.0, 10.0, 60.0, 60.0),
                Background::Color(RED),
            );
            renderer.fill_quad(
                quad(30.0, 30.0, 60.0, 60.0),
                Background::Color(GREEN),
            );
        });
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    // Where the two quads overlap only the front one may show. Fading each
    // primitive on its own would let the red behind bleed through.
    let (r, g, b) = rgb(&bytes, 50, 50);
    assert!(r < 24, "red bled through the overlap: r={r}");
    assert!(g > 90, "green missing in the overlap: g={g}");
    assert!(b < 24, "unexpected blue in the overlap: b={b}");

    // Where only one quad is, half faded: the same as a quad drawn outside a
    // group at 0.5.
    let (r, g, _) = rgb(&bytes, 18, 50);
    assert!(r > 90, "red missing behind the front quad: r={r}");
    assert!(g < 24, "unexpected green beside the front quad: g={g}");

    // Outside the group the frame is untouched.
    let (r, g, b) = rgb(&bytes, 2, 2);
    assert!(
        r < 8 && g < 8 && b < 8,
        "background is not black: {r},{g},{b}"
    );
}

#[test]
fn nested_groups_multiply() {
    let single = |opacity: f32| {
        move |renderer: &mut Renderer| {
            renderer.with_opacity(
                rect(10.0, 10.0, 60.0, 60.0),
                opacity,
                |renderer| {
                    renderer.fill_quad(
                        quad(10.0, 10.0, 60.0, 60.0),
                        Background::Color(RED),
                    );
                },
            );
        }
    };

    let nested = |renderer: &mut Renderer| {
        renderer.with_opacity(rect(10.0, 10.0, 60.0, 60.0), 0.5, |renderer| {
            renderer.with_opacity(
                rect(10.0, 10.0, 60.0, 60.0),
                0.5,
                |renderer| {
                    renderer.fill_quad(
                        quad(10.0, 10.0, 60.0, 60.0),
                        Background::Color(RED),
                    );
                },
            );
        });
    };

    let Some(bytes) = render(nested) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };
    let nested_red = rgb(&bytes, 40, 40).0;

    let Some(bytes) = render(single(0.25)) else {
        unreachable!()
    };
    let quarter_red = rgb(&bytes, 40, 40).0;

    let Some(bytes) = render(single(0.5)) else {
        unreachable!()
    };
    let half_red = rgb(&bytes, 40, 40).0;

    assert!(
        nested_red.abs_diff(quarter_red) <= 6,
        "0.5 inside 0.5 (r={nested_red}) should look like 0.25 (r={quarter_red})"
    );
    assert!(
        nested_red + 10 < half_red,
        "0.5 inside 0.5 (r={nested_red}) should be darker than 0.5 (r={half_red})"
    );
}

#[test]
fn an_opaque_group_draws_as_if_it_were_not_there() {
    let Some(grouped) = render(|renderer| {
        renderer.with_opacity(rect(10.0, 10.0, 60.0, 60.0), 1.0, |renderer| {
            renderer.fill_quad(
                quad(10.0, 10.0, 60.0, 60.0),
                Background::Color(RED),
            );
        });
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    let Some(plain) = render(|renderer| {
        renderer
            .fill_quad(quad(10.0, 10.0, 60.0, 60.0), Background::Color(RED));
    }) else {
        unreachable!()
    };

    assert_eq!(grouped, plain, "an opaque group changed the picture");
}

#[test]
fn a_groups_corners_are_cut_out() {
    let Some(bytes) = render(|renderer| {
        renderer.with_group(
            rect(20.0, 20.0, 60.0, 60.0),
            Group::opacity(1.0).radius(24.0),
            |renderer| {
                renderer.fill_quad(
                    quad(20.0, 20.0, 60.0, 60.0),
                    Background::Color(GREEN),
                );
            },
        );
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    // The very corner of the bounds falls outside the rounded corner.
    let (r, g, b) = rgb(&bytes, 21, 21);
    assert!(
        r < 8 && g < 8 && b < 8,
        "the corner was not cut out: {r},{g},{b}"
    );

    // The middle of the group is untouched.
    let (r, g, _) = rgb(&bytes, 50, 50);
    assert!(g > 240 && r < 12, "the group is not green: r={r} g={g}");
}

#[test]
fn a_transformed_group_rotates_and_moves_its_content() {
    let Some(bytes) = render(|renderer| {
        let bounds = rect(20.0, 20.0, 40.0, 40.0);
        let center = bounds.center();
        let transformation =
            Transformation::translate(center.x + 20.0, center.y + 10.0)
                * Transformation::rotate(std::f32::consts::FRAC_PI_2)
                * Transformation::translate(-center.x, -center.y);

        renderer.with_group(
            bounds,
            Group::opacity(1.0).transformed(transformation),
            |renderer| {
                renderer.fill_quad(
                    quad(20.0, 20.0, 40.0, 20.0),
                    Background::Color(GREEN),
                );
            },
        );
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    // The source's top half is the destination's right half, moved by (20, 10).
    let (r, g, b) = rgb(&bytes, 70, 50);
    assert!(
        g > 240 && r < 12 && b < 12,
        "rotated content missing: {r},{g},{b}"
    );

    // Where it was, and where the source's bottom half would have gone, is clean.
    let (r, g, b) = rgb(&bytes, 30, 30);
    assert!(
        r < 8 && g < 8 && b < 8,
        "content left at its old place: {r},{g},{b}"
    );

    let (r, g, b) = rgb(&bytes, 70, 20);
    assert!(
        r < 8 && g < 8 && b < 8,
        "unrotated part appeared: {r},{g},{b}"
    );
}

#[test]
fn a_backdrop_is_blurred_under_its_group() {
    let Some(bytes) = render(|renderer| {
        renderer.fill_quad(quad(0.0, 0.0, 50.0, 100.0), Background::Color(RED));
        renderer
            .fill_quad(quad(50.0, 0.0, 50.0, 100.0), Background::Color(BLUE));

        // No content: the panel is only its blurred backdrop.
        renderer.start_group(
            rect(30.0, 20.0, 40.0, 60.0),
            Group::backdrop(8.0).radius(8.0),
        );
        renderer.end_group();
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    // On the seam inside the panel the two colors meet softly: neither the
    // sharp red the left side was nor the sharp blue the right side was.
    let (r, _, b) = rgb(&bytes, 49, 50);
    assert!(
        r > 20 && r < 235 && b > 20 && b < 235,
        "the seam was not blurred: r={r} b={b}"
    );

    // Away from the seam the panel shows what is behind it.
    let (r, _, b) = rgb(&bytes, 36, 50);
    assert!(r > b, "the left of the panel should be red: r={r} b={b}");

    // Above the panel the seam stays sharp.
    let (r, _, b) = rgb(&bytes, 48, 10);
    assert!(
        r > 240 && b < 12,
        "the seam above the panel is soft: r={r} b={b}"
    );
    let (r, _, b) = rgb(&bytes, 52, 10);
    assert!(
        b > 240 && r < 12,
        "the seam above the panel is soft: r={r} b={b}"
    );
}

#[test]
fn a_faded_backdrop_window_fades_the_blur_with_it() {
    let render_with = |opacity: f32| {
        render(move |renderer| {
            renderer
                .fill_quad(quad(0.0, 0.0, 50.0, 100.0), Background::Color(RED));
            renderer.fill_quad(
                quad(50.0, 0.0, 50.0, 100.0),
                Background::Color(BLUE),
            );

            renderer.start_group(
                rect(30.0, 20.0, 40.0, 60.0),
                Group::backdrop(8.0).faded(opacity),
            );
            renderer.end_group();
        })
    };

    let Some(faded) = render_with(0.0) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    // At zero opacity neither the blur nor anything else of the group shows:
    // the seam is as sharp as it was drawn.
    let (r, _, b) = rgb(&faded, 49, 50);
    assert!(
        r > 240 && b < 12,
        "a group at zero opacity left marks: r={r} b={b}"
    );
}

#[test]
fn a_groups_content_sits_on_its_blurred_backdrop() {
    let Some(bytes) = render(|renderer| {
        renderer.fill_quad(quad(0.0, 0.0, 50.0, 100.0), Background::Color(RED));
        renderer
            .fill_quad(quad(50.0, 0.0, 50.0, 100.0), Background::Color(BLUE));

        renderer
            .start_group(rect(30.0, 20.0, 40.0, 60.0), Group::backdrop(8.0));
        // A green square in the middle of the panel, over the blurred seam.
        renderer
            .fill_quad(quad(40.0, 40.0, 20.0, 20.0), Background::Color(GREEN));
        renderer.end_group();
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    let (r, g, b) = rgb(&bytes, 50, 50);
    assert!(
        g > 240 && r < 12 && b < 12,
        "the group's own content was not drawn: {r},{g},{b}"
    );

    // The seam beside the content still shows the blur.
    let (r, _, b) = rgb(&bytes, 49, 25);
    assert!(
        r > 20 && r < 235 && b > 20 && b < 235,
        "the backdrop beside the content was not blurred: r={r} b={b}"
    );
}

#[test]
fn a_rounded_backdrop_is_cut_to_its_corners_too() {
    let Some(bytes) = render(|renderer| {
        renderer.fill_quad(quad(0.0, 0.0, 50.0, 100.0), Background::Color(RED));
        renderer
            .fill_quad(quad(50.0, 0.0, 50.0, 100.0), Background::Color(BLUE));

        renderer.start_group(
            rect(30.0, 20.0, 40.0, 60.0),
            Group::backdrop(8.0).radius(20.0),
        );
        renderer.end_group();
    }) else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    // The corner falls outside the rounded panel, so the sharp left side of
    // the backdrop is still there.
    let (r, _, b) = rgb(&bytes, 31, 21);
    assert!(
        r > 240 && b < 12,
        "the corner of the panel was not cut out: r={r} b={b}"
    );

    // Inside the panel, near the same corner, the seam is soft.
    let (r, _, b) = rgb(&bytes, 49, 50);
    assert!(
        r > 20 && r < 235 && b > 20 && b < 235,
        "the panel did not blur: r={r} b={b}"
    );
}

#[test]
fn a_group_at_twice_the_scale_cuts_the_same_corners() {
    let Some(mut renderer) =
        futures::executor::block_on(<Renderer as Headless>::new(
            Font::default(),
            Pixels(16.0),
            Some("wgpu"),
        ))
    else {
        eprintln!("skipping: no wgpu adapter");
        return;
    };

    renderer.reset(Rectangle::with_size(Size::new(100.0, 100.0)));
    renderer.with_group(
        rect(20.0, 20.0, 60.0, 60.0),
        Group::opacity(1.0).radius(24.0),
        |renderer| {
            renderer.fill_quad(
                quad(20.0, 20.0, 60.0, 60.0),
                Background::Color(GREEN),
            );
        },
    );

    let bytes = Headless::screenshot(
        &mut renderer,
        Size::new(200, 200),
        2.0,
        Color::BLACK,
    );

    let at = |x: u32, y: u32| {
        let i = ((y * 200 + x) * 4) as usize;
        (bytes[i], bytes[i + 1], bytes[i + 2])
    };

    let (r, g, b) = at(42, 42);
    assert!(
        r < 8 && g < 8 && b < 8,
        "the corner was not cut at twice the scale: {r},{g},{b}"
    );

    let (r, g, _) = at(100, 100);
    assert!(g > 240 && r < 12, "the group is not green: r={r} g={g}");
}
