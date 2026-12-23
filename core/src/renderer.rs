//! Write your own renderer.
#[cfg(debug_assertions)]
mod null;

use crate::border::Radius;
use crate::image;
use crate::{
    Background, Border, Color, Font, Pixels, Rectangle, Shadow, Size,
    Transformation, Vector,
};

/// A component that can be used by widgets to draw themselves on a screen.
pub trait Renderer {
    /// Starts recording a new layer.
    fn start_layer(&mut self, bounds: Rectangle);

    /// Ends recording a new layer.
    ///
    /// The new layer will clip its contents to the provided `bounds`.
    fn end_layer(&mut self);

    /// Draws the primitives recorded in the given closure in a new layer.
    ///
    /// The layer will clip its contents to the provided `bounds`.
    fn with_layer(&mut self, bounds: Rectangle, f: impl FnOnce(&mut Self)) {
        self.start_layer(bounds);
        f(self);
        self.end_layer();
    }

    /// Starts recording a group: everything drawn until [`end_group`] is
    /// composited back as a single picture, in the given `bounds`, with the
    /// given [`Group`] effect.
    ///
    /// A renderer without offscreen targets ignores the group and draws its
    /// contents as if the group was not there.
    ///
    /// [`end_group`]: Self::end_group
    fn start_group(&mut self, _bounds: Rectangle, _group: Group) {}

    /// Ends recording the current group.
    ///
    /// The contents are clipped to the bounds the group started in.
    fn end_group(&mut self) {}

    /// Draws the primitives recorded in the given closure as a group.
    ///
    /// See [`start_group`](Self::start_group).
    fn with_group(
        &mut self,
        bounds: Rectangle,
        group: Group,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_group(bounds, group);
        f(self);
        self.end_group();
    }

    /// Draws the primitives recorded in the given closure as a group at the
    /// given `opacity`, from `0.0` to `1.0`.
    ///
    /// The group is flattened first and faded as a whole, so what its contents
    /// overlap each other by does not show through the fade.
    fn with_opacity(
        &mut self,
        bounds: Rectangle,
        opacity: f32,
        f: impl FnOnce(&mut Self),
    ) {
        self.with_group(bounds, Group::opacity(opacity), f);
    }

    /// Starts recording with a new [`Transformation`].
    fn start_transformation(&mut self, transformation: Transformation);

    /// Ends recording a new layer.
    ///
    /// The new layer will clip its contents to the provided `bounds`.
    fn end_transformation(&mut self);

    /// Applies a [`Transformation`] to the primitives recorded in the given closure.
    fn with_transformation(
        &mut self,
        transformation: Transformation,
        f: impl FnOnce(&mut Self),
    ) {
        self.start_transformation(transformation);
        f(self);
        self.end_transformation();
    }

    /// Applies a translation to the primitives recorded in the given closure.
    fn with_translation(
        &mut self,
        translation: Vector,
        f: impl FnOnce(&mut Self),
    ) {
        self.with_transformation(
            Transformation::translate(translation.x, translation.y),
            f,
        );
    }

    /// Fills a [`Quad`] with the provided [`Background`].
    fn fill_quad(&mut self, quad: Quad, background: impl Into<Background>);

    /// Resets the [`Renderer`] to start drawing in the `new_bounds` from scratch.
    fn reset(&mut self, new_bounds: Rectangle);

    /// Creates an [`image::Allocation`] for the given [`image::Handle`] and calls the given callback with it.
    fn allocate_image(
        &mut self,
        handle: &image::Handle,
        callback: impl FnOnce(Result<image::Allocation, image::Error>)
        + Send
        + 'static,
    );
}

/// What is done to a group of primitives as one picture when it is put back
/// onto what was drawn before it, like CSS's `opacity` and `backdrop-filter`.
///
/// See [`Renderer::start_group`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Group {
    /// How opaque the group is, from `0.0` to `1.0`. `1.0` leaves it alone.
    pub opacity: f32,

    /// The corners of the group's bounds, cut out and left undrawn.
    pub border_radius: Radius,

    /// How much of what is drawn *behind* the group shows through it, as the
    /// standard deviation of a Gaussian in logical pixels. `0.0` leaves the
    /// backdrop alone.
    pub backdrop_blur: f32,

    /// A transformation applied to the whole flattened group when it is put
    /// back, in logical pixels about the origin.
    pub transform: Transformation,
}

impl Group {
    /// A group with no effect at all.
    pub const NONE: Self = Self {
        opacity: 1.0,
        border_radius: Radius {
            top_left: 0.0,
            top_right: 0.0,
            bottom_right: 0.0,
            bottom_left: 0.0,
        },
        backdrop_blur: 0.0,
        transform: Transformation::IDENTITY,
    };

    /// A group that is faded as a whole.
    pub const fn opacity(opacity: f32) -> Self {
        Self {
            opacity,
            ..Self::NONE
        }
    }

    /// A group that blurs what is behind it, by the given standard deviation
    /// in logical pixels.
    pub const fn backdrop(blur: f32) -> Self {
        Self {
            backdrop_blur: blur,
            ..Self::NONE
        }
    }

    /// Sets the corners left undrawn.
    pub fn radius(self, border_radius: impl Into<Radius>) -> Self {
        Self {
            border_radius: border_radius.into(),
            ..self
        }
    }

    /// Sets how opaque the group is.
    pub fn faded(self, opacity: f32) -> Self {
        Self { opacity, ..self }
    }

    /// Applies a transformation to the whole flattened group when it is put
    /// back, in logical pixels about the origin.
    pub fn transformed(self, transform: Transformation) -> Self {
        Self { transform, ..self }
    }

    /// Whether the group looks exactly like its contents drawn on their own,
    /// so a renderer can skip isolating it.
    pub fn is_noop(&self) -> bool {
        self.opacity >= 1.0
            && self.backdrop_blur <= 0.0
            && self.border_radius == Radius::default()
            && self.transform == Transformation::IDENTITY
    }
}

/// A polygon with four sides.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    /// The bounds of the [`Quad`].
    pub bounds: Rectangle,

    /// The [`Border`] of the [`Quad`]. The border is drawn on the inside of the [`Quad`].
    pub border: Border,

    /// The [`Shadow`] of the [`Quad`].
    pub shadow: Shadow,

    /// Whether the [`Quad`] should be snapped to the pixel grid.
    pub snap: bool,
}

impl Default for Quad {
    fn default() -> Self {
        Self {
            bounds: Rectangle::with_size(Size::ZERO),
            border: Border::default(),
            shadow: Shadow::default(),
            snap: cfg!(feature = "crisp"),
        }
    }
}

/// The styling attributes of a [`Renderer`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The text color
    pub text_color: Color,
}

impl Default for Style {
    fn default() -> Self {
        Style {
            text_color: Color::BLACK,
        }
    }
}

/// A headless renderer is a renderer that can render offscreen without
/// a window nor a compositor.
pub trait Headless {
    /// Creates a new [`Headless`] renderer;
    fn new(
        default_font: Font,
        default_text_size: Pixels,
        backend: Option<&str>,
    ) -> impl Future<Output = Option<Self>>
    where
        Self: Sized;

    /// Returns the unique name of the renderer.
    ///
    /// This name may be used by testing libraries to uniquely identify
    /// snapshots.
    fn name(&self) -> String;

    /// Draws offscreen into a screenshot, returning a collection of
    /// bytes representing the rendered pixels in RGBA order.
    fn screenshot(
        &mut self,
        size: Size<u32>,
        scale_factor: f32,
        background_color: Color,
    ) -> Vec<u8>;
}
