//! Scrollables let users navigate an endless amount of content with a scrollbar.
//!
//! # Example
//! ```no_run
//! # mod iced { pub mod widget { pub use iced_widget::*; } }
//! # pub type State = ();
//! # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
//! use iced::widget::{column, scrollable, space};
//!
//! enum Message {
//!     // ...
//! }
//!
//! fn view(state: &State) -> Element<'_, Message> {
//!     scrollable(column![
//!         "Scroll me!",
//!         space().height(3000),
//!         "You did it!",
//!     ]).into()
//! }
//! ```
use crate::container;
use crate::core::alignment;
use crate::core::animation::{Animation, Easing};
use crate::core::border::{self, Border};
use crate::core::layout;
use crate::core::mouse;
use crate::core::overlay;
use crate::core::renderer;
use crate::core::text;
use crate::core::time::{Duration, Instant};
use crate::core::touch;
use crate::core::widget;
use crate::core::widget::operation::{self, Operation};
use crate::core::widget::tree::{self, Tree};
use crate::core::window;
use crate::core::{
    self, Background, Clipboard, Color, Element, Event, InputMethod, Layout,
    Length, Padding, Pixels, Point, Rectangle, Shadow, Shell, Size, Theme,
    Vector, Widget,
};

pub use operation::scrollable::{AbsoluteOffset, RelativeOffset};

/// Lenis' `lerp`: the share of the remaining distance a wheel scroll covers per
/// 60Hz frame. The step is scaled by the real frame time.
const DEFAULT_SCROLL_LERP: f32 = 0.16;

/// The default wheel distance multiplier: a winit notch is `LineDelta * 60` and
/// the original browser baseline is ~120px, hence 2.
const DEFAULT_WHEEL_STEP: f32 = 2.0;

/// `animate opacity` / `animate width` on the original scrollbar thumb.
const SCROLLBAR_HOT_DURATION: Duration = Duration::from_millis(160);

/// `animate transform-scale` on the original scrollbar thumb.
const SCROLLBAR_PRESS_DURATION: Duration = Duration::from_millis(120);

/// `transform-scale: 0.9` while the thumb is dragged.
const SCROLLBAR_PRESS_SCALE: f32 = 0.1;

/// The two input kinds the scroll behaviour distinguishes.
enum ScrollSource {
    /// A notched wheel: a distance to ease the offset towards.
    Wheel { delta: Vector },
    /// A trackpad or its momentum: a motion to apply directly.
    Precise { delta: Vector },
}

/// How a scrollbar axis should be styled for the pointer's current state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScrollAxis {
    Vertical,
    Horizontal,
}

/// A widget that can vertically display an infinite amount of content with a
/// scrollbar.
///
/// # Example
/// ```no_run
/// # mod iced { pub mod widget { pub use iced_widget::*; } }
/// # pub type State = ();
/// # pub type Element<'a, Message> = iced_widget::core::Element<'a, Message, iced_widget::Theme, iced_widget::Renderer>;
/// use iced::widget::{column, scrollable, space};
///
/// enum Message {
///     // ...
/// }
///
/// fn view(state: &State) -> Element<'_, Message> {
///     scrollable(column![
///         "Scroll me!",
///         space().height(3000),
///         "You did it!",
///     ]).into()
/// }
/// ```
pub struct Scrollable<
    'a,
    Message,
    Theme = crate::Theme,
    Renderer = crate::Renderer,
> where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    id: Option<widget::Id>,
    width: Length,
    height: Length,
    direction: Direction,
    auto_scroll: bool,
    wheel_step: f32,
    scroll_lerp: f32,
    content: Element<'a, Message, Theme, Renderer>,
    on_scroll: Option<Box<dyn Fn(Viewport) -> Option<Message> + 'a>>,
    class: Theme::Class<'a>,
    last_status: Option<Status>,
}

impl<'a, Message, Theme, Renderer> Scrollable<'a, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    /// Creates a new vertical [`Scrollable`].
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
    ) -> Self {
        Self::with_direction(content, Direction::default())
    }

    /// Creates a new [`Scrollable`] with the given [`Direction`].
    pub fn with_direction(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        direction: impl Into<Direction>,
    ) -> Self {
        Scrollable {
            id: None,
            width: Length::Shrink,
            height: Length::Shrink,
            direction: direction.into(),
            auto_scroll: false,
            wheel_step: DEFAULT_WHEEL_STEP,
            scroll_lerp: DEFAULT_SCROLL_LERP,
            content: content.into(),
            on_scroll: None,
            class: Theme::default(),
            last_status: None,
        }
        .enclose()
    }

    fn enclose(mut self) -> Self {
        let size_hint = self.content.as_widget().size_hint();

        if self.direction.horizontal().is_none() {
            self.width = self.width.enclose(size_hint.width);
        }

        if self.direction.vertical().is_none() {
            self.height = self.height.enclose(size_hint.height);
        }

        self
    }

    /// Makes the [`Scrollable`] scroll horizontally, with default [`Scrollbar`] settings.
    pub fn horizontal(self) -> Self {
        self.direction(Direction::Horizontal(Scrollbar::default()))
    }

    /// Sets the [`Direction`] of the [`Scrollable`].
    pub fn direction(mut self, direction: impl Into<Direction>) -> Self {
        self.direction = direction.into();
        self.enclose()
    }

    /// Sets the [`widget::Id`] of the [`Scrollable`].
    pub fn id(mut self, id: impl Into<widget::Id>) -> Self {
        self.id = Some(id.into());
        self
    }

    /// Sets the width of the [`Scrollable`].
    pub fn width(mut self, width: impl Into<Length>) -> Self {
        self.width = width.into();
        self
    }

    /// Sets the height of the [`Scrollable`].
    pub fn height(mut self, height: impl Into<Length>) -> Self {
        self.height = height.into();
        self
    }

    /// Sets a function to call when the [`Scrollable`] is scrolled.
    ///
    /// The function takes the [`Viewport`] of the [`Scrollable`]
    pub fn on_scroll(mut self, f: impl Fn(Viewport) -> Message + 'a) -> Self {
        self.on_scroll = Some(Box::new(move |viewport| Some(f(viewport))));
        self
    }

    /// Sets a function to call when the [`Scrollable`] is scrolled, publishing
    /// a message only when the closure returns [`Some`].
    pub fn on_scroll_maybe(
        mut self,
        f: impl Fn(Viewport) -> Option<Message> + 'a,
    ) -> Self {
        self.on_scroll = Some(Box::new(f));
        self
    }

    /// Anchors the vertical [`Scrollable`] direction to the top.
    pub fn anchor_top(self) -> Self {
        self.anchor_y(Anchor::Start)
    }

    /// Anchors the vertical [`Scrollable`] direction to the bottom.
    pub fn anchor_bottom(self) -> Self {
        self.anchor_y(Anchor::End)
    }

    /// Anchors the horizontal [`Scrollable`] direction to the left.
    pub fn anchor_left(self) -> Self {
        self.anchor_x(Anchor::Start)
    }

    /// Anchors the horizontal [`Scrollable`] direction to the right.
    pub fn anchor_right(self) -> Self {
        self.anchor_x(Anchor::End)
    }

    /// Sets the [`Anchor`] of the horizontal direction of the [`Scrollable`], if applicable.
    pub fn anchor_x(mut self, alignment: Anchor) -> Self {
        match &mut self.direction {
            Direction::Horizontal(horizontal)
            | Direction::Both { horizontal, .. } => {
                horizontal.alignment = alignment;
            }
            Direction::Vertical { .. } => {}
        }

        self
    }

    /// Sets the [`Anchor`] of the vertical direction of the [`Scrollable`], if applicable.
    pub fn anchor_y(mut self, alignment: Anchor) -> Self {
        match &mut self.direction {
            Direction::Vertical(vertical)
            | Direction::Both { vertical, .. } => {
                vertical.alignment = alignment;
            }
            Direction::Horizontal { .. } => {}
        }

        self
    }

    /// Embeds the [`Scrollbar`] into the [`Scrollable`], instead of floating on top of the
    /// content.
    ///
    /// The `spacing` provided will be used as space between the [`Scrollbar`] and the contents
    /// of the [`Scrollable`].
    pub fn spacing(mut self, new_spacing: impl Into<Pixels>) -> Self {
        match &mut self.direction {
            Direction::Horizontal(scrollbar)
            | Direction::Vertical(scrollbar) => {
                scrollbar.spacing = Some(new_spacing.into().0);
            }
            Direction::Both { .. } => {}
        }

        self
    }

    /// Sets whether the user should be allowed to auto-scroll the [`Scrollable`]
    /// with the middle mouse button.
    ///
    /// By default, it is disabled.
    pub fn auto_scroll(mut self, auto_scroll: bool) -> Self {
        self.auto_scroll = auto_scroll;
        self
    }

    /// Sets the multiplier applied to line-based wheel notches.
    pub fn wheel_step(mut self, wheel_step: f32) -> Self {
        self.wheel_step = wheel_step;
        self
    }

    /// Sets the per-60Hz-frame share of the remaining distance a wheel scroll
    /// covers. `0.0` makes wheel input jump immediately.
    pub fn scroll_lerp(mut self, scroll_lerp: f32) -> Self {
        self.scroll_lerp = scroll_lerp.clamp(0.0, 1.0);
        self
    }

    /// Sets the style of this [`Scrollable`].
    #[must_use]
    pub fn style(mut self, style: impl Fn(&Theme, Status) -> Style + 'a) -> Self
    where
        Theme::Class<'a>: From<StyleFn<'a, Theme>>,
    {
        self.class = (Box::new(style) as StyleFn<'a, Theme>).into();
        self
    }

    /// Sets the style class of the [`Scrollable`].
    #[cfg(feature = "advanced")]
    #[must_use]
    pub fn class(mut self, class: impl Into<Theme::Class<'a>>) -> Self {
        self.class = class.into();
        self
    }
}

/// The direction of [`Scrollable`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Direction {
    /// Vertical scrolling
    Vertical(Scrollbar),
    /// Horizontal scrolling
    Horizontal(Scrollbar),
    /// Both vertical and horizontal scrolling
    Both {
        /// The properties of the vertical scrollbar.
        vertical: Scrollbar,
        /// The properties of the horizontal scrollbar.
        horizontal: Scrollbar,
    },
}

impl Direction {
    /// Returns the horizontal [`Scrollbar`], if any.
    pub fn horizontal(&self) -> Option<&Scrollbar> {
        match self {
            Self::Horizontal(scrollbar) => Some(scrollbar),
            Self::Both { horizontal, .. } => Some(horizontal),
            Self::Vertical(_) => None,
        }
    }

    /// Returns the vertical [`Scrollbar`], if any.
    pub fn vertical(&self) -> Option<&Scrollbar> {
        match self {
            Self::Vertical(scrollbar) => Some(scrollbar),
            Self::Both { vertical, .. } => Some(vertical),
            Self::Horizontal(_) => None,
        }
    }

    fn align(&self, delta: Vector) -> Vector {
        let horizontal_alignment =
            self.horizontal().map(|p| p.alignment).unwrap_or_default();

        let vertical_alignment =
            self.vertical().map(|p| p.alignment).unwrap_or_default();

        let align = |alignment: Anchor, delta: f32| match alignment {
            Anchor::Start => delta,
            Anchor::End => -delta,
        };

        Vector::new(
            align(horizontal_alignment, delta.x),
            align(vertical_alignment, delta.y),
        )
    }
}

impl Default for Direction {
    fn default() -> Self {
        Self::Vertical(Scrollbar::default())
    }
}

/// A scrollbar within a [`Scrollable`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scrollbar {
    width: f32,
    margin: f32,
    scroller_width: f32,
    scroller_hover_width: Option<f32>,
    scroller_min_length: f32,
    inset_start: f32,
    inset_end: f32,
    cross_inset: f32,
    alignment: Anchor,
    spacing: Option<f32>,
    visible: bool,
}

impl Default for Scrollbar {
    fn default() -> Self {
        Self {
            width: 10.0,
            margin: 0.0,
            scroller_width: 10.0,
            scroller_hover_width: None,
            scroller_min_length: 2.0,
            inset_start: 0.0,
            inset_end: 0.0,
            cross_inset: 0.0,
            alignment: Anchor::Start,
            spacing: None,
            visible: true,
        }
    }
}

impl Scrollbar {
    /// Creates new [`Scrollbar`] for use in a [`Scrollable`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a [`Scrollbar`] with zero width to allow a [`Scrollable`] to scroll without a visible
    /// scroller.
    pub fn hidden() -> Self {
        Self {
            visible: false,
            ..Self::default().width(0).scroller_width(0)
        }
    }

    /// Sets the scrollbar width of the [`Scrollbar`] .
    pub fn width(mut self, width: impl Into<Pixels>) -> Self {
        self.width = width.into().0.max(0.0);
        self
    }

    /// Sets the scrollbar margin of the [`Scrollbar`] .
    pub fn margin(mut self, margin: impl Into<Pixels>) -> Self {
        self.margin = margin.into().0;
        self
    }

    /// Sets the scroller width of the [`Scrollbar`] .
    pub fn scroller_width(mut self, scroller_width: impl Into<Pixels>) -> Self {
        self.scroller_width = scroller_width.into().0.max(0.0);
        self
    }

    /// Sets the scroller width while hovered or dragged.
    pub fn scroller_hover_width(
        mut self,
        scroller_hover_width: impl Into<Pixels>,
    ) -> Self {
        self.scroller_hover_width =
            Some(scroller_hover_width.into().0.max(0.0));
        self
    }

    /// Sets the minimum length of the scroller along the scroll axis.
    pub fn scroller_min_length(
        mut self,
        scroller_min_length: impl Into<Pixels>,
    ) -> Self {
        self.scroller_min_length = scroller_min_length.into().0.max(0.0);
        self
    }

    /// Sets the inset before the rail along the scroll axis.
    pub fn inset_start(mut self, inset: impl Into<Pixels>) -> Self {
        self.inset_start = inset.into().0.max(0.0);
        self
    }

    /// Sets the inset after the rail along the scroll axis.
    pub fn inset_end(mut self, inset: impl Into<Pixels>) -> Self {
        self.inset_end = inset.into().0.max(0.0);
        self
    }

    /// Sets the gap between the rail and the viewport edge on the cross axis.
    pub fn cross_inset(mut self, inset: impl Into<Pixels>) -> Self {
        self.cross_inset = inset.into().0.max(0.0);
        self
    }

    /// Sets the [`Anchor`] of the [`Scrollbar`] .
    pub fn anchor(mut self, alignment: Anchor) -> Self {
        self.alignment = alignment;
        self
    }

    /// Sets whether the [`Scrollbar`] should be embedded in the [`Scrollable`], using
    /// the given spacing between itself and the contents.
    ///
    /// An embedded [`Scrollbar`] will always be displayed, will take layout space,
    /// and will not float over the contents.
    pub fn spacing(mut self, spacing: impl Into<Pixels>) -> Self {
        self.spacing = Some(spacing.into().0);
        self
    }
}

/// The anchor of the scroller of the [`Scrollable`] relative to its [`Viewport`]
/// on a given axis.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Anchor {
    /// Scroller is anchoer to the start of the [`Viewport`].
    #[default]
    Start,
    /// Content is aligned to the end of the [`Viewport`].
    End,
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Scrollable<'_, Message, Theme, Renderer>
where
    Theme: Catalog,
    Renderer: text::Renderer,
{
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::new())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        Size {
            width: self.width,
            height: self.height,
        }
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let mut layout = |right_padding, bottom_padding| {
            layout::padded(
                limits,
                self.width,
                self.height,
                Padding {
                    right: right_padding,
                    bottom: bottom_padding,
                    ..Padding::ZERO
                },
                |limits| {
                    let is_horizontal = self.direction.horizontal().is_some();
                    let is_vertical = self.direction.vertical().is_some();

                    let child_limits = layout::Limits::with_compression(
                        limits.min(),
                        Size::new(
                            if is_horizontal {
                                f32::INFINITY
                            } else {
                                limits.max().width
                            },
                            if is_vertical {
                                f32::INFINITY
                            } else {
                                limits.max().height
                            },
                        ),
                        Size::new(is_horizontal, is_vertical),
                    );

                    self.content.as_widget_mut().layout(
                        &mut tree.children[0],
                        renderer,
                        &child_limits,
                    )
                },
            )
        };

        match self.direction {
            Direction::Vertical(Scrollbar {
                width,
                margin,
                spacing: Some(spacing),
                ..
            })
            | Direction::Horizontal(Scrollbar {
                width,
                margin,
                spacing: Some(spacing),
                ..
            }) => {
                let is_vertical =
                    matches!(self.direction, Direction::Vertical(_));

                let padding = width + margin * 2.0 + spacing;
                let state = tree.state.downcast_mut::<State>();

                let status_quo = layout(
                    if is_vertical && state.is_scrollbar_visible {
                        padding
                    } else {
                        0.0
                    },
                    if !is_vertical && state.is_scrollbar_visible {
                        padding
                    } else {
                        0.0
                    },
                );

                let is_scrollbar_visible = if is_vertical {
                    status_quo.children()[0].size().height
                        > status_quo.size().height
                } else {
                    status_quo.children()[0].size().width
                        > status_quo.size().width
                };

                if state.is_scrollbar_visible == is_scrollbar_visible {
                    status_quo
                } else {
                    log::trace!("Scrollbar status quo has changed");
                    state.is_scrollbar_visible = is_scrollbar_visible;

                    layout(
                        if is_vertical && state.is_scrollbar_visible {
                            padding
                        } else {
                            0.0
                        },
                        if !is_vertical && state.is_scrollbar_visible {
                            padding
                        } else {
                            0.0
                        },
                    )
                }
            }
            _ => layout(0.0, 0.0),
        }
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        let state = tree.state.downcast_mut::<State>();

        let bounds = layout.bounds();
        let content_layout = layout.children().next().unwrap();
        let content_bounds = content_layout.bounds();
        let translation =
            state.translation(self.direction, bounds, content_bounds);

        operation.scrollable(
            self.id.as_ref(),
            bounds,
            content_bounds,
            translation,
            state,
        );

        operation.traverse(&mut |operation| {
            self.content.as_widget_mut().operate(
                &mut tree.children[0],
                layout.children().next().unwrap(),
                renderer,
                operation,
            );
        });
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        _viewport: &Rectangle,
    ) {
        const AUTOSCROLL_DEADZONE: f32 = 20.0;
        const AUTOSCROLL_SMOOTHNESS: f32 = 1.5;

        let state = tree.state.downcast_mut::<State>();
        let bounds = layout.bounds();
        let now = match event {
            Event::Window(window::Event::RedrawRequested(now)) => *now,
            _ => Instant::now(),
        };
        let cursor_over_scrollable = cursor.position_over(bounds);

        let content = layout.children().next().unwrap();
        let content_bounds = content.bounds();

        let scrollbars =
            Scrollbars::new(state, self.direction, bounds, content_bounds);

        let (mouse_over_y_scrollbar, mouse_over_x_scrollbar) =
            scrollbars.is_mouse_over(cursor);

        let last_offsets = (state.offset_x, state.offset_y);

        if let Some(last_scrolled) = state.last_scrolled {
            let clear_transaction = match event {
                Event::Mouse(
                    mouse::Event::ButtonPressed(_)
                    | mouse::Event::ButtonReleased(_)
                    | mouse::Event::CursorLeft,
                ) => true,
                Event::Mouse(mouse::Event::CursorMoved { .. }) => {
                    last_scrolled.elapsed() > Duration::from_millis(100)
                }
                _ => last_scrolled.elapsed() > Duration::from_millis(1500),
            };

            if clear_transaction {
                state.last_scrolled = None;
            }
        }

        let mut update = || {
            if let Some(scroller_grabbed_at) = state.y_scroller_grabbed_at() {
                match event {
                    Event::Mouse(mouse::Event::CursorMoved { .. })
                    | Event::Touch(touch::Event::FingerMoved { .. }) => {
                        if let Some(scrollbar) = scrollbars.y {
                            let Some(cursor_position) =
                                cursor.land().position()
                            else {
                                return;
                            };

                            state.scroll_y_to(
                                scrollbar.scroll_percentage_y(
                                    scroller_grabbed_at,
                                    cursor_position,
                                ),
                                bounds,
                                content_bounds,
                            );

                            let _ = notify_scroll(
                                state,
                                &self.on_scroll,
                                bounds,
                                content_bounds,
                                shell,
                            );

                            shell.capture_event();
                        }
                    }
                    _ => {}
                }
            } else if mouse_over_y_scrollbar {
                match event {
                    Event::Mouse(mouse::Event::ButtonPressed(
                        mouse::Button::Left,
                    ))
                    | Event::Touch(touch::Event::FingerPressed { .. }) => {
                        let Some(cursor_position) = cursor.position() else {
                            return;
                        };

                        if let (Some(scroller_grabbed_at), Some(scrollbar)) = (
                            scrollbars.grab_y_scroller(cursor_position),
                            scrollbars.y,
                        ) {
                            state.scroll_y_to(
                                scrollbar.scroll_percentage_y(
                                    scroller_grabbed_at,
                                    cursor_position,
                                ),
                                bounds,
                                content_bounds,
                            );

                            state.interaction = Interaction::YScrollerGrabbed(
                                scroller_grabbed_at,
                            );

                            let _ = notify_scroll(
                                state,
                                &self.on_scroll,
                                bounds,
                                content_bounds,
                                shell,
                            );
                        }

                        shell.capture_event();
                    }
                    _ => {}
                }
            }

            if let Some(scroller_grabbed_at) = state.x_scroller_grabbed_at() {
                match event {
                    Event::Mouse(mouse::Event::CursorMoved { .. })
                    | Event::Touch(touch::Event::FingerMoved { .. }) => {
                        let Some(cursor_position) = cursor.land().position()
                        else {
                            return;
                        };

                        if let Some(scrollbar) = scrollbars.x {
                            state.scroll_x_to(
                                scrollbar.scroll_percentage_x(
                                    scroller_grabbed_at,
                                    cursor_position,
                                ),
                                bounds,
                                content_bounds,
                            );

                            let _ = notify_scroll(
                                state,
                                &self.on_scroll,
                                bounds,
                                content_bounds,
                                shell,
                            );
                        }

                        shell.capture_event();
                    }
                    _ => {}
                }
            } else if mouse_over_x_scrollbar {
                match event {
                    Event::Mouse(mouse::Event::ButtonPressed(
                        mouse::Button::Left,
                    ))
                    | Event::Touch(touch::Event::FingerPressed { .. }) => {
                        let Some(cursor_position) = cursor.position() else {
                            return;
                        };

                        if let (Some(scroller_grabbed_at), Some(scrollbar)) = (
                            scrollbars.grab_x_scroller(cursor_position),
                            scrollbars.x,
                        ) {
                            state.scroll_x_to(
                                scrollbar.scroll_percentage_x(
                                    scroller_grabbed_at,
                                    cursor_position,
                                ),
                                bounds,
                                content_bounds,
                            );

                            state.interaction = Interaction::XScrollerGrabbed(
                                scroller_grabbed_at,
                            );

                            let _ = notify_scroll(
                                state,
                                &self.on_scroll,
                                bounds,
                                content_bounds,
                                shell,
                            );

                            shell.capture_event();
                        }
                    }
                    _ => {}
                }
            }

            if matches!(state.interaction, Interaction::AutoScrolling { .. })
                && matches!(
                    event,
                    Event::Mouse(
                        mouse::Event::ButtonPressed(_)
                            | mouse::Event::WheelScrolled { .. }
                    ) | Event::Touch(_)
                        | Event::Keyboard(_)
                )
            {
                state.interaction = Interaction::None;
                shell.capture_event();
                shell.invalidate_layout();
                shell.request_redraw();
                return;
            }

            if state.last_scrolled.is_none()
                || !matches!(
                    event,
                    Event::Mouse(mouse::Event::WheelScrolled { .. })
                )
            {
                let translation =
                    state.translation(self.direction, bounds, content_bounds);

                let cursor = match cursor_over_scrollable {
                    Some(cursor_position)
                        if !(mouse_over_x_scrollbar
                            || mouse_over_y_scrollbar) =>
                    {
                        mouse::Cursor::Available(cursor_position + translation)
                    }
                    _ => cursor.levitate() + translation,
                };

                let had_input_method = shell.input_method().is_enabled();

                self.content.as_widget_mut().update(
                    &mut tree.children[0],
                    event,
                    content,
                    cursor,
                    renderer,
                    clipboard,
                    shell,
                    &Rectangle {
                        y: bounds.y + translation.y,
                        x: bounds.x + translation.x,
                        ..bounds
                    },
                );

                if !had_input_method
                    && let InputMethod::Enabled { cursor, .. } =
                        shell.input_method_mut()
                {
                    *cursor = *cursor - translation;
                }
            };

            if matches!(
                event,
                Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                    | Event::Touch(
                        touch::Event::FingerLifted { .. }
                            | touch::Event::FingerLost { .. }
                    )
            ) {
                state.interaction = Interaction::None;
                return;
            }

            if shell.is_event_captured() {
                return;
            }

            match event {
                Event::Mouse(mouse::Event::WheelScrolled { delta }) => {
                    if cursor_over_scrollable.is_none() {
                        return;
                    }

                    let source = match *delta {
                        mouse::ScrollDelta::Lines { x, y } => {
                            ScrollSource::Wheel {
                                delta: Vector::new(x, y),
                            }
                        }
                        mouse::ScrollDelta::Pixels { x, y } => {
                            ScrollSource::Precise {
                                delta: Vector::new(x, y),
                            }
                        }
                    };

                    let (delta, is_wheel) = match source {
                        ScrollSource::Wheel { delta } => {
                            (delta * 60.0 * self.wheel_step, true)
                        }
                        ScrollSource::Precise { delta } => (delta, false),
                    };

                    let aligned = match self.direction {
                        Direction::Vertical(_) => Vector::new(0.0, -delta.y),
                        Direction::Horizontal(_) => {
                            let scalar = if delta.x.abs() >= delta.y.abs() {
                                delta.x
                            } else {
                                delta.y
                            };

                            Vector::new(-scalar, 0.0)
                        }
                        Direction::Both { .. } => {
                            Vector::new(-delta.x, -delta.y)
                        }
                    };
                    let delta = self.direction.align(aligned);

                    let overflows = match self.direction {
                        Direction::Vertical(_) => {
                            content_bounds.height - bounds.height > 0.5
                        }
                        Direction::Horizontal(_) => {
                            content_bounds.width - bounds.width > 0.5
                        }
                        Direction::Both { .. } => {
                            content_bounds.height - bounds.height > 0.5
                                || content_bounds.width - bounds.width > 0.5
                        }
                    };

                    if !overflows {
                        shell.capture_event();
                        return;
                    }

                    if is_wheel {
                        state.scroll_target(
                            self.direction,
                            delta,
                            bounds,
                            content_bounds,
                        );
                        state.begin_smoothing(
                            self.direction,
                            bounds,
                            content_bounds,
                            now,
                        );
                        state.last_scrolled = Some(now);
                        shell.request_redraw();
                    } else {
                        state.jump_scroll(
                            self.direction,
                            delta,
                            bounds,
                            content_bounds,
                        );

                        let _ = notify_scroll(
                            state,
                            &self.on_scroll,
                            bounds,
                            content_bounds,
                            shell,
                        );
                    }

                    shell.capture_event();
                }
                Event::Mouse(mouse::Event::ButtonPressed(
                    mouse::Button::Middle,
                )) if self.auto_scroll
                    && matches!(state.interaction, Interaction::None) =>
                {
                    let Some(origin) = cursor_over_scrollable else {
                        return;
                    };

                    state.interaction = Interaction::AutoScrolling {
                        origin,
                        current: origin,
                        last_frame: None,
                    };

                    shell.capture_event();
                    shell.invalidate_layout();
                    shell.request_redraw();
                }
                Event::Touch(event)
                    if matches!(
                        state.interaction,
                        Interaction::TouchScrolling(_)
                    ) || (!mouse_over_y_scrollbar
                        && !mouse_over_x_scrollbar) =>
                {
                    match event {
                        touch::Event::FingerPressed { .. } => {
                            let Some(position) = cursor_over_scrollable else {
                                return;
                            };

                            state.interaction =
                                Interaction::TouchScrolling(position);
                        }
                        touch::Event::FingerMoved { .. } => {
                            let Interaction::TouchScrolling(
                                scroll_box_touched_at,
                            ) = state.interaction
                            else {
                                return;
                            };

                            let Some(cursor_position) = cursor.position()
                            else {
                                return;
                            };

                            let delta = Vector::new(
                                scroll_box_touched_at.x - cursor_position.x,
                                scroll_box_touched_at.y - cursor_position.y,
                            );

                            state.scroll(
                                self.direction.align(delta),
                                bounds,
                                content_bounds,
                            );

                            state.interaction =
                                Interaction::TouchScrolling(cursor_position);

                            // TODO: bubble up touch movements if not consumed.
                            let _ = notify_scroll(
                                state,
                                &self.on_scroll,
                                bounds,
                                content_bounds,
                                shell,
                            );
                        }
                        _ => {}
                    }

                    shell.capture_event();
                }
                Event::Mouse(mouse::Event::CursorMoved { position }) => {
                    if let Interaction::AutoScrolling {
                        origin,
                        last_frame,
                        ..
                    } = state.interaction
                    {
                        let delta = *position - origin;

                        state.interaction = Interaction::AutoScrolling {
                            origin,
                            current: *position,
                            last_frame,
                        };

                        if (delta.x.abs() >= AUTOSCROLL_DEADZONE
                            || delta.y.abs() >= AUTOSCROLL_DEADZONE)
                            && last_frame.is_none()
                        {
                            shell.request_redraw();
                        }
                    }
                }
                Event::Window(window::Event::RedrawRequested(now)) => {
                    let (scrolled, scrolling) = state.tick_scroll(
                        self.scroll_lerp,
                        self.direction,
                        bounds,
                        content_bounds,
                        *now,
                    );

                    if scrolled {
                        let _ = notify_scroll(
                            state,
                            &self.on_scroll,
                            bounds,
                            content_bounds,
                            shell,
                        );
                    }

                    if scrolling {
                        shell.request_redraw();
                    }

                    if let Interaction::AutoScrolling {
                        origin,
                        current,
                        last_frame,
                    } = state.interaction
                    {
                        if last_frame == Some(*now) {
                            shell.request_redraw();
                            return;
                        }

                        state.interaction = Interaction::AutoScrolling {
                            origin,
                            current,
                            last_frame: None,
                        };

                        let mut delta = current - origin;

                        if delta.x.abs() < AUTOSCROLL_DEADZONE {
                            delta.x = 0.0;
                        }

                        if delta.y.abs() < AUTOSCROLL_DEADZONE {
                            delta.y = 0.0;
                        }

                        if delta.x != 0.0 || delta.y != 0.0 {
                            let time_delta =
                                if let Some(last_frame) = last_frame {
                                    *now - last_frame
                                } else {
                                    Duration::ZERO
                                };

                            let scroll_factor = time_delta.as_secs_f32();

                            state.scroll(
                                self.direction.align(Vector::new(
                                    delta.x.signum()
                                        * delta
                                            .x
                                            .abs()
                                            .powf(AUTOSCROLL_SMOOTHNESS)
                                        * scroll_factor,
                                    delta.y.signum()
                                        * delta
                                            .y
                                            .abs()
                                            .powf(AUTOSCROLL_SMOOTHNESS)
                                        * scroll_factor,
                                )),
                                bounds,
                                content_bounds,
                            );

                            let has_scrolled = notify_scroll(
                                state,
                                &self.on_scroll,
                                bounds,
                                content_bounds,
                                shell,
                            );

                            if has_scrolled || time_delta.is_zero() {
                                state.interaction =
                                    Interaction::AutoScrolling {
                                        origin,
                                        current,
                                        last_frame: Some(*now),
                                    };

                                shell.request_redraw();
                            }

                            return;
                        }
                    }

                    let _ = notify_viewport(
                        state,
                        &self.on_scroll,
                        bounds,
                        content_bounds,
                        shell,
                    );
                }
                _ => {}
            }
        };

        update();

        let grabbed_x = state.x_scroller_grabbed_at().is_some();
        let grabbed_y = state.y_scroller_grabbed_at().is_some();
        let animation_changed = state.set_scrollbar_targets(
            mouse_over_x_scrollbar,
            mouse_over_y_scrollbar,
            grabbed_x,
            grabbed_y,
            now,
        );
        let animating = state.tick_scrollbar_animations(now);

        let status = if state.scrollers_grabbed() {
            Status::Dragged {
                is_horizontal_scrollbar_dragged: state
                    .x_scroller_grabbed_at()
                    .is_some(),
                is_vertical_scrollbar_dragged: state
                    .y_scroller_grabbed_at()
                    .is_some(),
                is_horizontal_scrollbar_disabled: scrollbars.is_x_disabled(),
                is_vertical_scrollbar_disabled: scrollbars.is_y_disabled(),
            }
        } else if cursor_over_scrollable.is_some() {
            Status::Hovered {
                is_horizontal_scrollbar_hovered: mouse_over_x_scrollbar,
                is_vertical_scrollbar_hovered: mouse_over_y_scrollbar,
                is_horizontal_scrollbar_disabled: scrollbars.is_x_disabled(),
                is_vertical_scrollbar_disabled: scrollbars.is_y_disabled(),
            }
        } else {
            Status::Active {
                is_horizontal_scrollbar_disabled: scrollbars.is_x_disabled(),
                is_vertical_scrollbar_disabled: scrollbars.is_y_disabled(),
            }
        };

        if let Event::Window(window::Event::RedrawRequested(_now)) = event {
            self.last_status = Some(status);
        }

        if last_offsets != (state.offset_x, state.offset_y)
            || animation_changed
            || animating
            || self
                .last_status
                .is_some_and(|last_status| last_status != status)
        {
            shell.request_redraw();
        }
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        defaults: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let state = tree.state.downcast_ref::<State>();

        let bounds = layout.bounds();
        let content_layout = layout.children().next().unwrap();
        let content_bounds = content_layout.bounds();

        let Some(visible_bounds) = bounds.intersection(viewport) else {
            return;
        };

        let scrollbars =
            Scrollbars::new(state, self.direction, bounds, content_bounds);

        let cursor_over_scrollable = cursor.position_over(bounds);
        let (mouse_over_y_scrollbar, mouse_over_x_scrollbar) =
            scrollbars.is_mouse_over(cursor);

        let translation =
            state.translation(self.direction, bounds, content_bounds);

        let cursor = match cursor_over_scrollable {
            Some(cursor_position)
                if !(mouse_over_x_scrollbar || mouse_over_y_scrollbar) =>
            {
                mouse::Cursor::Available(cursor_position + translation)
            }
            _ => mouse::Cursor::Unavailable,
        };

        let style = theme.style(
            &self.class,
            self.last_status.unwrap_or(Status::Active {
                is_horizontal_scrollbar_disabled: false,
                is_vertical_scrollbar_disabled: false,
            }),
        );

        let disabled_x = scrollbars.is_x_disabled();
        let disabled_y = scrollbars.is_y_disabled();
        let grabbed_x = state.x_scroller_grabbed_at().is_some();
        let grabbed_y = state.y_scroller_grabbed_at().is_some();
        let base_style = theme.style(
            &self.class,
            Status::Active {
                is_horizontal_scrollbar_disabled: disabled_x,
                is_vertical_scrollbar_disabled: disabled_y,
            },
        );
        let y_hot_style = theme.style(
            &self.class,
            axis_status(
                ScrollAxis::Vertical,
                mouse_over_x_scrollbar,
                mouse_over_y_scrollbar,
                grabbed_x,
                grabbed_y,
                disabled_x,
                disabled_y,
            ),
        );
        let x_hot_style = theme.style(
            &self.class,
            axis_status(
                ScrollAxis::Horizontal,
                mouse_over_x_scrollbar,
                mouse_over_y_scrollbar,
                grabbed_x,
                grabbed_y,
                disabled_x,
                disabled_y,
            ),
        );
        let vertical_rail = blend_rail(
            base_style.vertical_rail,
            y_hot_style.vertical_rail,
            state.hot_y.value,
        );
        let horizontal_rail = blend_rail(
            base_style.horizontal_rail,
            x_hot_style.horizontal_rail,
            state.hot_x.value,
        );

        container::draw_background(renderer, &style.container, layout.bounds());

        // Draw inner content
        if scrollbars.active() {
            renderer.with_layer(visible_bounds, |renderer| {
                renderer.with_translation(
                    Vector::new(-translation.x, -translation.y),
                    |renderer| {
                        self.content.as_widget().draw(
                            &tree.children[0],
                            renderer,
                            theme,
                            defaults,
                            content_layout,
                            cursor,
                            &Rectangle {
                                y: visible_bounds.y + translation.y,
                                x: visible_bounds.x + translation.x,
                                ..visible_bounds
                            },
                        );
                    },
                );
            });

            let draw_scrollbar = |renderer: &mut Renderer,
                                  style: Rail,
                                  scrollbar: &internals::Scrollbar,
                                  press: f32| {
                if scrollbar.bounds.width > 0.0
                    && scrollbar.bounds.height > 0.0
                    && (style.background.is_some()
                        || (style.border.color != Color::TRANSPARENT
                            && style.border.width > 0.0))
                {
                    renderer.fill_quad(
                        renderer::Quad {
                            bounds: scrollbar.bounds,
                            border: style.border,
                            ..renderer::Quad::default()
                        },
                        style
                            .background
                            .unwrap_or(Background::Color(Color::TRANSPARENT)),
                    );
                }

                if let Some(scroller) = scrollbar.scroller
                    && scroller.bounds.width > 0.0
                    && scroller.bounds.height > 0.0
                    && (style.scroller.background
                        != Background::Color(Color::TRANSPARENT)
                        || (style.scroller.border.color != Color::TRANSPARENT
                            && style.scroller.border.width > 0.0))
                {
                    let scale =
                        1.0 - SCROLLBAR_PRESS_SCALE * press.clamp(0.0, 1.0);
                    let raw = scroller.bounds;
                    let bounds = Rectangle {
                        x: raw.x + raw.width * (1.0 - scale) / 2.0,
                        y: raw.y + raw.height * (1.0 - scale) / 2.0,
                        width: raw.width * scale,
                        height: raw.height * scale,
                    };

                    renderer.fill_quad(
                        renderer::Quad {
                            bounds,
                            border: style.scroller.border,
                            ..renderer::Quad::default()
                        },
                        style.scroller.background,
                    );
                }
            };

            renderer.with_layer(
                Rectangle {
                    width: (visible_bounds.width + 2.0).min(viewport.width),
                    height: (visible_bounds.height + 2.0).min(viewport.height),
                    ..visible_bounds
                },
                |renderer| {
                    if let Some(scrollbar) = scrollbars.y {
                        draw_scrollbar(
                            renderer,
                            vertical_rail,
                            &scrollbar,
                            state.press_y.value,
                        );
                    }

                    if let Some(scrollbar) = scrollbars.x {
                        draw_scrollbar(
                            renderer,
                            horizontal_rail,
                            &scrollbar,
                            state.press_x.value,
                        );
                    }

                    if let (Some(x), Some(y)) = (scrollbars.x, scrollbars.y) {
                        let background =
                            style.gap.or(style.container.background);

                        if let Some(background) = background {
                            renderer.fill_quad(
                                renderer::Quad {
                                    bounds: Rectangle {
                                        x: y.bounds.x,
                                        y: x.bounds.y,
                                        width: y.bounds.width,
                                        height: x.bounds.height,
                                    },
                                    ..renderer::Quad::default()
                                },
                                background,
                            );
                        }
                    }
                },
            );
        } else {
            self.content.as_widget().draw(
                &tree.children[0],
                renderer,
                theme,
                defaults,
                content_layout,
                cursor,
                &Rectangle {
                    x: visible_bounds.x + translation.x,
                    y: visible_bounds.y + translation.y,
                    ..visible_bounds
                },
            );
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        _viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let cursor_over_scrollable = cursor.position_over(bounds);

        let content_layout = layout.children().next().unwrap();
        let content_bounds = content_layout.bounds();

        let scrollbars =
            Scrollbars::new(state, self.direction, bounds, content_bounds);

        let (mouse_over_y_scrollbar, mouse_over_x_scrollbar) =
            scrollbars.is_mouse_over(cursor);

        if state.scrollers_grabbed() {
            return mouse::Interaction::None;
        }

        let translation =
            state.translation(self.direction, bounds, content_bounds);

        let cursor = match cursor_over_scrollable {
            Some(cursor_position)
                if !(mouse_over_x_scrollbar || mouse_over_y_scrollbar) =>
            {
                mouse::Cursor::Available(cursor_position + translation)
            }
            _ => cursor.levitate() + translation,
        };

        self.content.as_widget().mouse_interaction(
            &tree.children[0],
            content_layout,
            cursor,
            &Rectangle {
                y: bounds.y + translation.y,
                x: bounds.x + translation.x,
                ..bounds
            },
            renderer,
        )
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        let state = tree.state.downcast_ref::<State>();
        let bounds = layout.bounds();
        let content_layout = layout.children().next().unwrap();
        let content_bounds = content_layout.bounds();
        let visible_bounds = bounds.intersection(viewport).unwrap_or(*viewport);
        let offset = state.translation(self.direction, bounds, content_bounds);

        let overlay = self.content.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.children().next().unwrap(),
            renderer,
            &visible_bounds,
            translation - offset,
        );

        let icon = if let Interaction::AutoScrolling { origin, .. } =
            state.interaction
        {
            let scrollbars =
                Scrollbars::new(state, self.direction, bounds, content_bounds);

            Some(overlay::Element::new(Box::new(AutoScrollIcon {
                origin,
                vertical: scrollbars.y.is_some(),
                horizontal: scrollbars.x.is_some(),
                class: &self.class,
            })))
        } else {
            None
        };

        match (overlay, icon) {
            (None, None) => None,
            (None, Some(icon)) => Some(icon),
            (Some(overlay), None) => Some(overlay),
            (Some(overlay), Some(icon)) => Some(overlay::Element::new(
                Box::new(overlay::Group::with_children(vec![overlay, icon])),
            )),
        }
    }
}

struct AutoScrollIcon<'a, Class> {
    origin: Point,
    vertical: bool,
    horizontal: bool,
    class: &'a Class,
}

impl<Class> AutoScrollIcon<'_, Class> {
    const SIZE: f32 = 40.0;
    const DOT: f32 = Self::SIZE / 10.0;
    const PADDING: f32 = Self::SIZE / 10.0;
}

impl<Message, Theme, Renderer> core::Overlay<Message, Theme, Renderer>
    for AutoScrollIcon<'_, Theme::Class<'_>>
where
    Renderer: text::Renderer,
    Theme: Catalog,
{
    fn layout(&mut self, _renderer: &Renderer, _bounds: Size) -> layout::Node {
        layout::Node::new(Size::new(Self::SIZE, Self::SIZE))
            .move_to(self.origin - Vector::new(Self::SIZE, Self::SIZE) / 2.0)
    }

    fn draw(
        &self,
        renderer: &mut Renderer,
        theme: &Theme,
        _style: &renderer::Style,
        layout: Layout<'_>,
        _cursor: mouse::Cursor,
    ) {
        let bounds = layout.bounds();
        let style = theme
            .style(
                self.class,
                Status::Active {
                    is_horizontal_scrollbar_disabled: false,
                    is_vertical_scrollbar_disabled: false,
                },
            )
            .auto_scroll;

        renderer.with_layer(Rectangle::INFINITE, |renderer| {
            renderer.fill_quad(
                renderer::Quad {
                    bounds,
                    border: style.border,
                    shadow: style.shadow,
                    snap: false,
                },
                style.background,
            );

            renderer.fill_quad(
                renderer::Quad {
                    bounds: Rectangle::new(
                        bounds.center()
                            - Vector::new(Self::DOT, Self::DOT) / 2.0,
                        Size::new(Self::DOT, Self::DOT),
                    ),
                    border: border::rounded(bounds.width),
                    snap: false,
                    ..renderer::Quad::default()
                },
                style.icon,
            );

            let arrow = core::Text {
                content: String::new(),
                bounds: bounds.size(),
                size: Pixels::from(12),
                line_height: text::LineHeight::Relative(1.0),
                font: Renderer::ICON_FONT,
                align_x: text::Alignment::Center,
                align_y: alignment::Vertical::Center,
                shaping: text::Shaping::Basic,
                wrapping: text::Wrapping::None,
            };

            if self.vertical {
                renderer.fill_text(
                    core::Text {
                        content: Renderer::SCROLL_UP_ICON.to_string(),
                        align_y: alignment::Vertical::Top,
                        ..arrow
                    },
                    Point::new(bounds.center_x(), bounds.y + Self::PADDING),
                    style.icon,
                    bounds,
                );

                renderer.fill_text(
                    core::Text {
                        content: Renderer::SCROLL_DOWN_ICON.to_string(),
                        align_y: alignment::Vertical::Bottom,
                        ..arrow
                    },
                    Point::new(
                        bounds.center_x(),
                        bounds.y + bounds.height - Self::PADDING - 0.5,
                    ),
                    style.icon,
                    bounds,
                );
            }

            if self.horizontal {
                renderer.fill_text(
                    core::Text {
                        content: Renderer::SCROLL_LEFT_ICON.to_string(),
                        align_x: text::Alignment::Left,
                        ..arrow
                    },
                    Point::new(
                        bounds.x + Self::PADDING + 1.0,
                        bounds.center_y() + 1.0,
                    ),
                    style.icon,
                    bounds,
                );

                renderer.fill_text(
                    core::Text {
                        content: Renderer::SCROLL_RIGHT_ICON.to_string(),
                        align_x: text::Alignment::Right,
                        ..arrow
                    },
                    Point::new(
                        bounds.x + bounds.width - Self::PADDING - 1.0,
                        bounds.center_y() + 1.0,
                    ),
                    style.icon,
                    bounds,
                );
            }
        });
    }

    fn index(&self) -> f32 {
        f32::MAX
    }
}

impl<'a, Message, Theme, Renderer>
    From<Scrollable<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a + Catalog,
    Renderer: 'a + text::Renderer,
{
    fn from(
        text_input: Scrollable<'a, Message, Theme, Renderer>,
    ) -> Element<'a, Message, Theme, Renderer> {
        Element::new(text_input)
    }
}

fn notify_scroll<Message>(
    state: &mut State,
    on_scroll: &Option<Box<dyn Fn(Viewport) -> Option<Message> + '_>>,
    bounds: Rectangle,
    content_bounds: Rectangle,
    shell: &mut Shell<'_, Message>,
) -> bool {
    if notify_viewport(state, on_scroll, bounds, content_bounds, shell) {
        state.last_scrolled = Some(Instant::now());
        // Always request a redraw when the offset moved, even if `on_scroll`
        // is unset or suppressed its message (e.g. trackpad scroll / thumb drag).
        shell.request_redraw();

        true
    } else {
        false
    }
}

fn notify_viewport<Message>(
    state: &mut State,
    on_scroll: &Option<Box<dyn Fn(Viewport) -> Option<Message> + '_>>,
    bounds: Rectangle,
    content_bounds: Rectangle,
    shell: &mut Shell<'_, Message>,
) -> bool {
    if content_bounds.width <= bounds.width
        && content_bounds.height <= bounds.height
    {
        return false;
    }

    let viewport = Viewport {
        offset_x: state.offset_x,
        offset_y: state.offset_y,
        bounds,
        content_bounds,
    };

    // Don't publish redundant viewports to shell
    if let Some(last_notified) = state.last_notified {
        let last_relative_offset = last_notified.relative_offset();
        let current_relative_offset = viewport.relative_offset();

        let last_absolute_offset = last_notified.absolute_offset();
        let current_absolute_offset = viewport.absolute_offset();

        let unchanged = |a: f32, b: f32| {
            (a - b).abs() <= f32::EPSILON || (a.is_nan() && b.is_nan())
        };

        if last_notified.bounds == bounds
            && last_notified.content_bounds == content_bounds
            && unchanged(last_relative_offset.x, current_relative_offset.x)
            && unchanged(last_relative_offset.y, current_relative_offset.y)
            && unchanged(last_absolute_offset.x, current_absolute_offset.x)
            && unchanged(last_absolute_offset.y, current_absolute_offset.y)
        {
            return false;
        }
    }

    state.last_notified = Some(viewport);

    if let Some(on_scroll) = on_scroll
        && let Some(message) = on_scroll(viewport)
    {
        shell.publish(message);
    }

    true
}

#[derive(Debug, Clone)]
struct State {
    offset_y: Offset,
    offset_x: Offset,
    target_y: Offset,
    target_x: Offset,
    interaction: Interaction,
    last_notified: Option<Viewport>,
    last_scrolled: Option<Instant>,
    is_scrollbar_visible: bool,
    scrolling_y: bool,
    scrolling_x: bool,
    last_tick_y: Option<Instant>,
    last_tick_x: Option<Instant>,
    hot_y: Tween,
    hot_x: Tween,
    press_y: Tween,
    press_x: Tween,
}

#[derive(Debug, Clone, Copy)]
enum Interaction {
    None,
    YScrollerGrabbed(f32),
    XScrollerGrabbed(f32),
    TouchScrolling(Point),
    AutoScrolling {
        origin: Point,
        current: Point,
        last_frame: Option<Instant>,
    },
}

#[derive(Debug, Clone)]
struct Tween {
    animation: Animation<f32>,
    value: f32,
    target: f32,
}

impl Tween {
    fn new(duration: Duration) -> Self {
        Self {
            animation: Animation::new(0.0)
                .duration(duration)
                .easing(Easing::Linear),
            value: 0.0,
            target: 0.0,
        }
    }

    fn set(&mut self, target: f32, now: Instant) -> bool {
        if self.target == target {
            return false;
        }

        self.target = target;
        self.animation.go_mut(target, now);
        true
    }

    fn update(&mut self, now: Instant) -> bool {
        self.value = self.animation.interpolate_with(|value| value, now);
        self.animation.is_animating(now)
    }
}

impl Default for State {
    fn default() -> Self {
        Self {
            offset_y: Offset::Absolute(0.0),
            offset_x: Offset::Absolute(0.0),
            target_y: Offset::Absolute(0.0),
            target_x: Offset::Absolute(0.0),
            interaction: Interaction::None,
            last_notified: None,
            last_scrolled: None,
            is_scrollbar_visible: true,
            scrolling_y: false,
            scrolling_x: false,
            last_tick_y: None,
            last_tick_x: None,
            hot_y: Tween::new(SCROLLBAR_HOT_DURATION),
            hot_x: Tween::new(SCROLLBAR_HOT_DURATION),
            press_y: Tween::new(SCROLLBAR_PRESS_DURATION),
            press_x: Tween::new(SCROLLBAR_PRESS_DURATION),
        }
    }
}

impl operation::Scrollable for State {
    fn snap_to(&mut self, offset: RelativeOffset<Option<f32>>) {
        State::snap_to(self, offset);
    }

    fn scroll_to(&mut self, offset: AbsoluteOffset<Option<f32>>) {
        State::scroll_to(self, offset);
    }

    fn scroll_to_animated(&mut self, offset: AbsoluteOffset<Option<f32>>) {
        State::scroll_to_animated(self, offset);
    }

    fn scroll_by(
        &mut self,
        offset: AbsoluteOffset,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        State::scroll_by(self, offset, bounds, content_bounds);
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Offset {
    Absolute(f32),
    Relative(f32),
}

impl Offset {
    fn absolute(self, viewport: f32, content: f32) -> f32 {
        match self {
            Offset::Absolute(absolute) => {
                absolute.min((content - viewport).max(0.0))
            }
            Offset::Relative(percentage) => {
                ((content - viewport) * percentage).max(0.0)
            }
        }
    }

    fn translation(
        self,
        viewport: f32,
        content: f32,
        alignment: Anchor,
    ) -> f32 {
        let offset = self.absolute(viewport, content);

        match alignment {
            Anchor::Start => offset,
            Anchor::End => ((content - viewport).max(0.0) - offset).max(0.0),
        }
    }
}

/// The current [`Viewport`] of the [`Scrollable`].
#[derive(Debug, Clone, Copy)]
pub struct Viewport {
    offset_x: Offset,
    offset_y: Offset,
    bounds: Rectangle,
    content_bounds: Rectangle,
}

impl Viewport {
    /// Returns the [`AbsoluteOffset`] of the current [`Viewport`].
    pub fn absolute_offset(&self) -> AbsoluteOffset {
        let x = self
            .offset_x
            .absolute(self.bounds.width, self.content_bounds.width);
        let y = self
            .offset_y
            .absolute(self.bounds.height, self.content_bounds.height);

        AbsoluteOffset { x, y }
    }

    /// Returns the [`AbsoluteOffset`] of the current [`Viewport`], but with its
    /// alignment reversed.
    ///
    /// This method can be useful to switch the alignment of a [`Scrollable`]
    /// while maintaining its scrolling position.
    pub fn absolute_offset_reversed(&self) -> AbsoluteOffset {
        let AbsoluteOffset { x, y } = self.absolute_offset();

        AbsoluteOffset {
            x: (self.content_bounds.width - self.bounds.width).max(0.0) - x,
            y: (self.content_bounds.height - self.bounds.height).max(0.0) - y,
        }
    }

    /// Returns the [`RelativeOffset`] of the current [`Viewport`].
    pub fn relative_offset(&self) -> RelativeOffset {
        let AbsoluteOffset { x, y } = self.absolute_offset();

        let x = x / (self.content_bounds.width - self.bounds.width);
        let y = y / (self.content_bounds.height - self.bounds.height);

        RelativeOffset { x, y }
    }

    /// Returns the bounds of the current [`Viewport`].
    pub fn bounds(&self) -> Rectangle {
        self.bounds
    }

    /// Returns the content bounds of the current [`Viewport`].
    pub fn content_bounds(&self) -> Rectangle {
        self.content_bounds
    }
}

impl State {
    fn new() -> Self {
        State::default()
    }

    fn scroll(
        &mut self,
        delta: Vector<f32>,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        if bounds.height < content_bounds.height {
            let max = content_bounds.height - bounds.height;
            let next =
                (self.offset_y.absolute(bounds.height, content_bounds.height)
                    + delta.y)
                    .clamp(0.0, max);
            self.offset_y = Offset::Absolute(next);
            self.target_y = Offset::Absolute(next);
            self.scrolling_y = false;
            self.last_tick_y = None;
        }

        if bounds.width < content_bounds.width {
            let max = content_bounds.width - bounds.width;
            let next =
                (self.offset_x.absolute(bounds.width, content_bounds.width)
                    + delta.x)
                    .clamp(0.0, max);
            self.offset_x = Offset::Absolute(next);
            self.target_x = Offset::Absolute(next);
            self.scrolling_x = false;
            self.last_tick_x = None;
        }
    }

    fn jump_scroll(
        &mut self,
        direction: Direction,
        delta: Vector<f32>,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        if direction.vertical().is_some() {
            let max = (content_bounds.height - bounds.height).max(0.0);
            let next =
                (self.offset_y.absolute(bounds.height, content_bounds.height)
                    + delta.y)
                    .clamp(0.0, max);
            self.offset_y = Offset::Absolute(next);
            self.target_y = Offset::Absolute(next);
            self.scrolling_y = false;
            self.last_tick_y = None;
        }

        if direction.horizontal().is_some() {
            let max = (content_bounds.width - bounds.width).max(0.0);
            let next =
                (self.offset_x.absolute(bounds.width, content_bounds.width)
                    + delta.x)
                    .clamp(0.0, max);
            self.offset_x = Offset::Absolute(next);
            self.target_x = Offset::Absolute(next);
            self.scrolling_x = false;
            self.last_tick_x = None;
        }
    }

    fn scroll_target(
        &mut self,
        direction: Direction,
        delta: Vector<f32>,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        if direction.vertical().is_some() {
            let max = (content_bounds.height - bounds.height).max(0.0);
            let target = self
                .target_y
                .absolute(bounds.height, content_bounds.height)
                .clamp(0.0, max);
            self.target_y =
                Offset::Absolute((target + delta.y).clamp(0.0, max));
        }

        if direction.horizontal().is_some() {
            let max = (content_bounds.width - bounds.width).max(0.0);
            let target = self
                .target_x
                .absolute(bounds.width, content_bounds.width)
                .clamp(0.0, max);
            self.target_x =
                Offset::Absolute((target + delta.x).clamp(0.0, max));
        }
    }

    fn begin_smoothing(
        &mut self,
        direction: Direction,
        bounds: Rectangle,
        content_bounds: Rectangle,
        now: Instant,
    ) {
        if direction.vertical().is_some() {
            let max = (content_bounds.height - bounds.height).max(0.0);
            let current = self
                .offset_y
                .absolute(bounds.height, content_bounds.height)
                .clamp(0.0, max);
            let target = self
                .target_y
                .absolute(bounds.height, content_bounds.height)
                .clamp(0.0, max);

            if (target - current).abs() > 0.5 && !self.scrolling_y {
                self.scrolling_y = true;
                self.last_tick_y = Some(now);
            }
        }

        if direction.horizontal().is_some() {
            let max = (content_bounds.width - bounds.width).max(0.0);
            let current = self
                .offset_x
                .absolute(bounds.width, content_bounds.width)
                .clamp(0.0, max);
            let target = self
                .target_x
                .absolute(bounds.width, content_bounds.width)
                .clamp(0.0, max);

            if (target - current).abs() > 0.5 && !self.scrolling_x {
                self.scrolling_x = true;
                self.last_tick_x = Some(now);
            }
        }
    }

    fn tick_scroll(
        &mut self,
        lerp: f32,
        direction: Direction,
        bounds: Rectangle,
        content_bounds: Rectangle,
        now: Instant,
    ) -> (bool, bool) {
        let mut changed = false;
        let mut animating = false;

        if direction.vertical().is_some() {
            let (axis_changed, axis_animating) = tick_axis(
                &mut self.offset_y,
                &mut self.target_y,
                &mut self.scrolling_y,
                &mut self.last_tick_y,
                lerp,
                bounds.height,
                content_bounds.height,
                now,
            );
            changed |= axis_changed;
            animating |= axis_animating;
        }

        if direction.horizontal().is_some() {
            let (axis_changed, axis_animating) = tick_axis(
                &mut self.offset_x,
                &mut self.target_x,
                &mut self.scrolling_x,
                &mut self.last_tick_x,
                lerp,
                bounds.width,
                content_bounds.width,
                now,
            );
            changed |= axis_changed;
            animating |= axis_animating;
        }

        (changed, animating)
    }

    fn scroll_y_to(
        &mut self,
        percentage: f32,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        let max = (content_bounds.height - bounds.height).max(0.0);
        let offset = Offset::Absolute(percentage.clamp(0.0, 1.0) * max);
        self.offset_y = offset;
        self.target_y = offset;
        self.scrolling_y = false;
        self.last_tick_y = None;
    }

    fn scroll_x_to(
        &mut self,
        percentage: f32,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        let max = (content_bounds.width - bounds.width).max(0.0);
        let offset = Offset::Absolute(percentage.clamp(0.0, 1.0) * max);
        self.offset_x = offset;
        self.target_x = offset;
        self.scrolling_x = false;
        self.last_tick_x = None;
    }

    fn snap_to(&mut self, offset: RelativeOffset<Option<f32>>) {
        if let Some(x) = offset.x {
            let x = Offset::Relative(x.clamp(0.0, 1.0));
            self.offset_x = x;
            self.target_x = x;
            self.scrolling_x = false;
            self.last_tick_x = None;
        }

        if let Some(y) = offset.y {
            let y = Offset::Relative(y.clamp(0.0, 1.0));
            self.offset_y = y;
            self.target_y = y;
            self.scrolling_y = false;
            self.last_tick_y = None;
        }
    }

    fn scroll_to(&mut self, offset: AbsoluteOffset<Option<f32>>) {
        if let Some(x) = offset.x {
            let x = Offset::Absolute(x.max(0.0));
            self.offset_x = x;
            self.target_x = x;
            self.scrolling_x = false;
            self.last_tick_x = None;
        }

        if let Some(y) = offset.y {
            let y = Offset::Absolute(y.max(0.0));
            self.offset_y = y;
            self.target_y = y;
            self.scrolling_y = false;
            self.last_tick_y = None;
        }
    }

    fn scroll_to_animated(&mut self, offset: AbsoluteOffset<Option<f32>>) {
        if let Some(x) = offset.x {
            self.target_x = Offset::Absolute(x.max(0.0));
        }

        if let Some(y) = offset.y {
            self.target_y = Offset::Absolute(y.max(0.0));
        }
    }

    fn set_scrollbar_targets(
        &mut self,
        hover_x: bool,
        hover_y: bool,
        grabbed_x: bool,
        grabbed_y: bool,
        now: Instant,
    ) -> bool {
        let mut changed = false;
        changed |= self.hot_x.set(f32::from(hover_x || grabbed_x), now);
        changed |= self.hot_y.set(f32::from(hover_y || grabbed_y), now);
        changed |= self.press_x.set(f32::from(grabbed_x), now);
        changed |= self.press_y.set(f32::from(grabbed_y), now);
        changed
    }

    fn tick_scrollbar_animations(&mut self, now: Instant) -> bool {
        let mut animating = false;
        animating |= self.hot_x.update(now);
        animating |= self.hot_y.update(now);
        animating |= self.press_x.update(now);
        animating |= self.press_y.update(now);
        animating
    }

    /// Scroll by the provided [`AbsoluteOffset`].
    fn scroll_by(
        &mut self,
        offset: AbsoluteOffset,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) {
        self.scroll(Vector::new(offset.x, offset.y), bounds, content_bounds);
    }

    /// Returns the scrolling translation of the [`State`], given a [`Direction`],
    /// the bounds of the [`Scrollable`] and its contents.
    fn translation(
        &self,
        direction: Direction,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) -> Vector {
        Vector::new(
            if let Some(horizontal) = direction.horizontal() {
                self.offset_x.translation(
                    bounds.width,
                    content_bounds.width,
                    horizontal.alignment,
                )
            } else {
                0.0
            },
            if let Some(vertical) = direction.vertical() {
                self.offset_y.translation(
                    bounds.height,
                    content_bounds.height,
                    vertical.alignment,
                )
            } else {
                0.0
            },
        )
    }

    fn scrollers_grabbed(&self) -> bool {
        matches!(
            self.interaction,
            Interaction::YScrollerGrabbed(_) | Interaction::XScrollerGrabbed(_),
        )
    }

    pub fn y_scroller_grabbed_at(&self) -> Option<f32> {
        let Interaction::YScrollerGrabbed(at) = self.interaction else {
            return None;
        };

        Some(at)
    }

    pub fn x_scroller_grabbed_at(&self) -> Option<f32> {
        let Interaction::XScrollerGrabbed(at) = self.interaction else {
            return None;
        };

        Some(at)
    }
}

fn tick_axis(
    offset: &mut Offset,
    target: &mut Offset,
    scrolling: &mut bool,
    last_tick: &mut Option<Instant>,
    lerp: f32,
    viewport: f32,
    content: f32,
    now: Instant,
) -> (bool, bool) {
    let max = (content - viewport).max(0.0);
    let target_absolute = target.absolute(viewport, content).clamp(0.0, max);
    *target = Offset::Absolute(target_absolute);

    let current = offset.absolute(viewport, content).clamp(0.0, max);
    let mut changed = false;

    if let Offset::Absolute(value) = *offset
        && (value - current).abs() > f32::EPSILON
    {
        *offset = Offset::Absolute(current);
        changed = true;
    }

    let remaining = target_absolute - current;

    if remaining.abs() > 0.5 {
        if !*scrolling {
            *scrolling = true;
            *last_tick = Some(now);
        } else {
            let last = last_tick.unwrap_or(now);

            if last == now {
                return (changed, true);
            }

            let elapsed =
                now.duration_since(last).as_secs_f32().clamp(0.004, 0.05);
            let factor = if lerp <= 0.0 {
                1.0
            } else {
                1.0 - (1.0 - lerp).powf(elapsed * 60.0)
            };
            let next = if lerp <= 0.0 {
                target_absolute
            } else {
                (current + remaining * factor).clamp(0.0, max)
            };

            if (target_absolute - next).abs() <= 0.5 {
                *offset = Offset::Absolute(target_absolute);
                *scrolling = false;
                *last_tick = None;
                return (true, false);
            }

            *offset = Offset::Absolute(next);
            *last_tick = Some(now);
            return (true, true);
        }

        return (changed, true);
    }

    *scrolling = false;
    *last_tick = None;

    if (current - target_absolute).abs() > f32::EPSILON {
        *offset = Offset::Absolute(target_absolute);
        return (true, false);
    }

    (changed, false)
}

#[derive(Debug)]
/// State of both [`Scrollbar`]s.
struct Scrollbars {
    y: Option<internals::Scrollbar>,
    x: Option<internals::Scrollbar>,
}

impl Scrollbars {
    /// Create y and/or x scrollbar(s) if content is overflowing the [`Scrollable`] bounds.
    fn new(
        state: &State,
        direction: Direction,
        bounds: Rectangle,
        content_bounds: Rectangle,
    ) -> Self {
        let translation = state.translation(direction, bounds, content_bounds);

        let show_scrollbar_x = direction
            .horizontal()
            .filter(|_| content_bounds.width - bounds.width > 0.5);

        let show_scrollbar_y = direction
            .vertical()
            .filter(|_| content_bounds.height - bounds.height > 0.5);

        let y_scrollbar = show_scrollbar_y.map(|vertical| {
            let Scrollbar {
                width,
                margin,
                scroller_width,
                scroller_hover_width,
                scroller_min_length,
                inset_start,
                inset_end,
                cross_inset,
                alignment,
                visible,
                ..
            } = *vertical;

            if !visible {
                let empty = Rectangle {
                    x: bounds.x,
                    y: bounds.y,
                    width: 0.0,
                    height: 0.0,
                };

                return internals::Scrollbar {
                    bounds: empty,
                    hit_bounds: empty,
                    scroller: None,
                    alignment,
                    disabled: true,
                };
            }

            let hover_width = scroller_hover_width
                .unwrap_or(scroller_width)
                .max(scroller_width);
            let cross = cross_inset + margin;
            let track = Rectangle {
                x: bounds.x + bounds.width - cross - width,
                y: bounds.y + inset_start,
                width,
                height: (bounds.height - inset_start - inset_end).max(0.0),
            };
            let overhang = (hover_width - scroller_width).max(0.0);
            let hit_bounds = Rectangle {
                x: track.x - overhang,
                y: track.y,
                width: overhang + scroller_width,
                height: track.height,
            };

            let content_length = content_bounds.height.max(bounds.height);
            let ratio = if content_length > 0.0 {
                bounds.height / content_length
            } else {
                1.0
            };
            let scroller_length = (track.height * ratio)
                .max(scroller_min_length)
                .min(track.height);
            let max_scroll = (content_bounds.height - bounds.height).max(0.0);
            let travel = (track.height - scroller_length).max(0.0);
            let offset = if max_scroll > 0.0 {
                (translation.y / max_scroll).clamp(0.0, 1.0) * travel
            } else {
                0.0
            };
            let thickness = scroller_width
                + (hover_width - scroller_width)
                    * state.hot_y.value.clamp(0.0, 1.0);
            let far_edge = track.x + scroller_width;
            let scroller =
                (scroller_length > 0.0).then_some(internals::Scroller {
                    bounds: Rectangle {
                        x: far_edge - thickness,
                        y: track.y + offset,
                        width: thickness,
                        height: scroller_length,
                    },
                    length: scroller_length,
                });

            internals::Scrollbar {
                bounds: track,
                hit_bounds,
                scroller,
                alignment,
                disabled: content_bounds.height <= bounds.height + 0.5,
            }
        });

        let x_scrollbar = show_scrollbar_x.map(|horizontal| {
            let Scrollbar {
                width,
                margin,
                scroller_width,
                scroller_hover_width,
                scroller_min_length,
                inset_start,
                inset_end,
                cross_inset,
                alignment,
                visible,
                ..
            } = *horizontal;

            if !visible {
                let empty = Rectangle {
                    x: bounds.x,
                    y: bounds.y,
                    width: 0.0,
                    height: 0.0,
                };

                return internals::Scrollbar {
                    bounds: empty,
                    hit_bounds: empty,
                    scroller: None,
                    alignment,
                    disabled: true,
                };
            }

            let hover_width = scroller_hover_width
                .unwrap_or(scroller_width)
                .max(scroller_width);
            let cross = cross_inset + margin;
            let track = Rectangle {
                x: bounds.x + inset_start,
                y: bounds.y + bounds.height - cross - width,
                width: (bounds.width - inset_start - inset_end).max(0.0),
                height: width,
            };
            let overhang = (hover_width - scroller_width).max(0.0);
            let hit_bounds = Rectangle {
                x: track.x,
                y: track.y - overhang,
                width: track.width,
                height: overhang + scroller_width,
            };

            let content_length = content_bounds.width.max(bounds.width);
            let ratio = if content_length > 0.0 {
                bounds.width / content_length
            } else {
                1.0
            };
            let scroller_length = (track.width * ratio)
                .max(scroller_min_length)
                .min(track.width);
            let max_scroll = (content_bounds.width - bounds.width).max(0.0);
            let travel = (track.width - scroller_length).max(0.0);
            let offset = if max_scroll > 0.0 {
                (translation.x / max_scroll).clamp(0.0, 1.0) * travel
            } else {
                0.0
            };
            let thickness = scroller_width
                + (hover_width - scroller_width)
                    * state.hot_x.value.clamp(0.0, 1.0);
            let far_edge = track.y + scroller_width;
            let scroller =
                (scroller_length > 0.0).then_some(internals::Scroller {
                    bounds: Rectangle {
                        x: track.x + offset,
                        y: far_edge - thickness,
                        width: scroller_length,
                        height: thickness,
                    },
                    length: scroller_length,
                });

            internals::Scrollbar {
                bounds: track,
                hit_bounds,
                scroller,
                alignment,
                disabled: content_bounds.width <= bounds.width + 0.5,
            }
        });

        Self {
            y: y_scrollbar,
            x: x_scrollbar,
        }
    }

    fn is_mouse_over(&self, cursor: mouse::Cursor) -> (bool, bool) {
        if let Some(cursor_position) = cursor.position() {
            (
                self.y
                    .as_ref()
                    .map(|scrollbar| scrollbar.is_mouse_over(cursor_position))
                    .unwrap_or(false),
                self.x
                    .as_ref()
                    .map(|scrollbar| scrollbar.is_mouse_over(cursor_position))
                    .unwrap_or(false),
            )
        } else {
            (false, false)
        }
    }

    fn is_y_disabled(&self) -> bool {
        self.y.map(|y| y.disabled).unwrap_or(false)
    }

    fn is_x_disabled(&self) -> bool {
        self.x.map(|x| x.disabled).unwrap_or(false)
    }

    fn grab_y_scroller(&self, cursor_position: Point) -> Option<f32> {
        let scrollbar = self.y?;
        let scroller = scrollbar.scroller?;

        if !scrollbar.hit_bounds.contains(cursor_position)
            || scrollbar.bounds.height <= scroller.length
        {
            return None;
        }

        Some(
            if cursor_position.y >= scroller.bounds.y
                && cursor_position.y
                    <= scroller.bounds.y + scroller.bounds.height
            {
                (cursor_position.y - scroller.bounds.y) / scroller.bounds.height
            } else {
                0.5
            },
        )
    }

    fn grab_x_scroller(&self, cursor_position: Point) -> Option<f32> {
        let scrollbar = self.x?;
        let scroller = scrollbar.scroller?;

        if !scrollbar.hit_bounds.contains(cursor_position)
            || scrollbar.bounds.width <= scroller.length
        {
            return None;
        }

        Some(
            if cursor_position.x >= scroller.bounds.x
                && cursor_position.x
                    <= scroller.bounds.x + scroller.bounds.width
            {
                (cursor_position.x - scroller.bounds.x) / scroller.bounds.width
            } else {
                0.5
            },
        )
    }

    fn active(&self) -> bool {
        self.y.is_some() || self.x.is_some()
    }
}

pub(super) mod internals {
    use crate::core::{Point, Rectangle};

    use super::Anchor;

    #[derive(Debug, Copy, Clone)]
    pub struct Scrollbar {
        pub bounds: Rectangle,
        pub hit_bounds: Rectangle,
        pub scroller: Option<Scroller>,
        pub alignment: Anchor,
        pub disabled: bool,
    }

    impl Scrollbar {
        /// Returns whether the mouse is over the scrollbar or not.
        pub fn is_mouse_over(&self, cursor_position: Point) -> bool {
            self.hit_bounds.contains(cursor_position)
        }

        /// Returns the y-axis scrolled percentage from the cursor position.
        pub fn scroll_percentage_y(
            &self,
            grabbed_at: f32,
            cursor_position: Point,
        ) -> f32 {
            if let Some(scroller) = self.scroller {
                let travel = self.bounds.height - scroller.length;

                if travel <= 0.0 {
                    return 0.0;
                }

                let percentage = (cursor_position.y
                    - self.bounds.y
                    - scroller.length * grabbed_at)
                    / travel;

                match self.alignment {
                    Anchor::Start => percentage,
                    Anchor::End => 1.0 - percentage,
                }
            } else {
                0.0
            }
        }

        /// Returns the x-axis scrolled percentage from the cursor position.
        pub fn scroll_percentage_x(
            &self,
            grabbed_at: f32,
            cursor_position: Point,
        ) -> f32 {
            if let Some(scroller) = self.scroller {
                let travel = self.bounds.width - scroller.length;

                if travel <= 0.0 {
                    return 0.0;
                }

                let percentage = (cursor_position.x
                    - self.bounds.x
                    - scroller.length * grabbed_at)
                    / travel;

                match self.alignment {
                    Anchor::Start => percentage,
                    Anchor::End => 1.0 - percentage,
                }
            } else {
                0.0
            }
        }
    }

    /// The handle of a [`Scrollbar`].
    #[derive(Debug, Clone, Copy)]
    pub struct Scroller {
        /// The bounds of the [`Scroller`], before the press scale.
        pub bounds: Rectangle,
        /// The length of the scroller along the scroll axis.
        pub length: f32,
    }
}

fn axis_status(
    axis: ScrollAxis,
    hover_x: bool,
    hover_y: bool,
    grabbed_x: bool,
    grabbed_y: bool,
    disabled_x: bool,
    disabled_y: bool,
) -> Status {
    match axis {
        ScrollAxis::Vertical => {
            if grabbed_y {
                Status::Dragged {
                    is_horizontal_scrollbar_dragged: false,
                    is_vertical_scrollbar_dragged: true,
                    is_horizontal_scrollbar_disabled: disabled_x,
                    is_vertical_scrollbar_disabled: disabled_y,
                }
            } else if hover_y {
                Status::Hovered {
                    is_horizontal_scrollbar_hovered: false,
                    is_vertical_scrollbar_hovered: true,
                    is_horizontal_scrollbar_disabled: disabled_x,
                    is_vertical_scrollbar_disabled: disabled_y,
                }
            } else {
                Status::Active {
                    is_horizontal_scrollbar_disabled: disabled_x,
                    is_vertical_scrollbar_disabled: disabled_y,
                }
            }
        }
        ScrollAxis::Horizontal => {
            if grabbed_x {
                Status::Dragged {
                    is_horizontal_scrollbar_dragged: true,
                    is_vertical_scrollbar_dragged: false,
                    is_horizontal_scrollbar_disabled: disabled_x,
                    is_vertical_scrollbar_disabled: disabled_y,
                }
            } else if hover_x {
                Status::Hovered {
                    is_horizontal_scrollbar_hovered: true,
                    is_vertical_scrollbar_hovered: false,
                    is_horizontal_scrollbar_disabled: disabled_x,
                    is_vertical_scrollbar_disabled: disabled_y,
                }
            } else {
                Status::Active {
                    is_horizontal_scrollbar_disabled: disabled_x,
                    is_vertical_scrollbar_disabled: disabled_y,
                }
            }
        }
    }
}

fn blend_rail(base: Rail, hot: Rail, factor: f32) -> Rail {
    let factor = factor.clamp(0.0, 1.0);

    Rail {
        background: blend_background(base.background, hot.background, factor),
        border: blend_border(base.border, hot.border, factor),
        scroller: Scroller {
            background: blend_background(
                Some(base.scroller.background),
                Some(hot.scroller.background),
                factor,
            )
            .unwrap_or(base.scroller.background),
            border: blend_border(
                base.scroller.border,
                hot.scroller.border,
                factor,
            ),
        },
    }
}

fn blend_background(
    base: Option<Background>,
    hot: Option<Background>,
    factor: f32,
) -> Option<Background> {
    match (base, hot) {
        (Some(Background::Color(base)), Some(Background::Color(hot))) => {
            Some(Background::Color(blend_color(base, hot, factor)))
        }
        (base, hot) => {
            if factor >= 0.5 {
                hot.or(base)
            } else {
                base.or(hot)
            }
        }
    }
}

fn blend_border(base: Border, hot: Border, factor: f32) -> Border {
    Border {
        color: blend_color(base.color, hot.color, factor),
        width: base.width + (hot.width - base.width) * factor,
        radius: if factor >= 0.5 {
            hot.radius
        } else {
            base.radius
        },
    }
}

fn blend_color(base: Color, hot: Color, factor: f32) -> Color {
    Color {
        r: base.r + (hot.r - base.r) * factor,
        g: base.g + (hot.g - base.g) * factor,
        b: base.b + (hot.b - base.b) * factor,
        a: base.a + (hot.a - base.a) * factor,
    }
}

/// The possible status of a [`Scrollable`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// The [`Scrollable`] can be interacted with.
    Active {
        /// Whether or not the horizontal scrollbar is disabled meaning the content isn't overflowing.
        is_horizontal_scrollbar_disabled: bool,
        /// Whether or not the vertical scrollbar is disabled meaning the content isn't overflowing.
        is_vertical_scrollbar_disabled: bool,
    },
    /// The [`Scrollable`] is being hovered.
    Hovered {
        /// Indicates if the horizontal scrollbar is being hovered.
        is_horizontal_scrollbar_hovered: bool,
        /// Indicates if the vertical scrollbar is being hovered.
        is_vertical_scrollbar_hovered: bool,
        /// Whether or not the horizontal scrollbar is disabled meaning the content isn't overflowing.
        is_horizontal_scrollbar_disabled: bool,
        /// Whether or not the vertical scrollbar is disabled meaning the content isn't overflowing.
        is_vertical_scrollbar_disabled: bool,
    },
    /// The [`Scrollable`] is being dragged.
    Dragged {
        /// Indicates if the horizontal scrollbar is being dragged.
        is_horizontal_scrollbar_dragged: bool,
        /// Indicates if the vertical scrollbar is being dragged.
        is_vertical_scrollbar_dragged: bool,
        /// Whether or not the horizontal scrollbar is disabled meaning the content isn't overflowing.
        is_horizontal_scrollbar_disabled: bool,
        /// Whether or not the vertical scrollbar is disabled meaning the content isn't overflowing.
        is_vertical_scrollbar_disabled: bool,
    },
}

/// The appearance of a scrollable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Style {
    /// The [`container::Style`] of a scrollable.
    pub container: container::Style,
    /// The vertical [`Rail`] appearance.
    pub vertical_rail: Rail,
    /// The horizontal [`Rail`] appearance.
    pub horizontal_rail: Rail,
    /// The [`Background`] of the gap between a horizontal and vertical scrollbar.
    pub gap: Option<Background>,
    /// The appearance of the [`AutoScroll`] overlay.
    pub auto_scroll: AutoScroll,
}

/// The appearance of the scrollbar of a scrollable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rail {
    /// The [`Background`] of a scrollbar.
    pub background: Option<Background>,
    /// The [`Border`] of a scrollbar.
    pub border: Border,
    /// The appearance of the [`Scroller`] of a scrollbar.
    pub scroller: Scroller,
}

/// The appearance of the scroller of a scrollable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Scroller {
    /// The [`Background`] of the scroller.
    pub background: Background,
    /// The [`Border`] of the scroller.
    pub border: Border,
}

/// The appearance of the autoscroll overlay of a scrollable.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AutoScroll {
    /// The [`Background`] of the [`AutoScroll`] overlay.
    pub background: Background,
    /// The [`Border`] of the [`AutoScroll`] overlay.
    pub border: Border,
    /// Thje [`Shadow`] of the [`AutoScroll`] overlay.
    pub shadow: Shadow,
    /// The [`Color`] for the arrow icons of the [`AutoScroll`] overlay.
    pub icon: Color,
}

/// The theme catalog of a [`Scrollable`].
pub trait Catalog {
    /// The item class of the [`Catalog`].
    type Class<'a>;

    /// The default class produced by the [`Catalog`].
    fn default<'a>() -> Self::Class<'a>;

    /// The [`Style`] of a class with the given status.
    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style;
}

/// A styling function for a [`Scrollable`].
pub type StyleFn<'a, Theme> = Box<dyn Fn(&Theme, Status) -> Style + 'a>;

impl Catalog for Theme {
    type Class<'a> = StyleFn<'a, Self>;

    fn default<'a>() -> Self::Class<'a> {
        Box::new(default)
    }

    fn style(&self, class: &Self::Class<'_>, status: Status) -> Style {
        class(self, status)
    }
}

/// The default style of a [`Scrollable`].
pub fn default(theme: &Theme, status: Status) -> Style {
    let palette = theme.extended_palette();

    let scrollbar = Rail {
        background: Some(palette.background.weak.color.into()),
        border: border::rounded(2),
        scroller: Scroller {
            background: palette.background.strongest.color.into(),
            border: border::rounded(2),
        },
    };

    let auto_scroll = AutoScroll {
        background: palette.background.base.color.scale_alpha(0.9).into(),
        border: border::rounded(u32::MAX)
            .width(1)
            .color(palette.background.base.text.scale_alpha(0.8)),
        shadow: Shadow {
            color: Color::BLACK.scale_alpha(0.7),
            offset: Vector::ZERO,
            blur_radius: 2.0,
        },
        icon: palette.background.base.text.scale_alpha(0.8),
    };

    match status {
        Status::Active { .. } => Style {
            container: container::Style::default(),
            vertical_rail: scrollbar,
            horizontal_rail: scrollbar,
            gap: None,
            auto_scroll,
        },
        Status::Hovered {
            is_horizontal_scrollbar_hovered,
            is_vertical_scrollbar_hovered,
            ..
        } => {
            let hovered_scrollbar = Rail {
                scroller: Scroller {
                    background: palette.primary.strong.color.into(),
                    ..scrollbar.scroller
                },
                ..scrollbar
            };

            Style {
                container: container::Style::default(),
                vertical_rail: if is_vertical_scrollbar_hovered {
                    hovered_scrollbar
                } else {
                    scrollbar
                },
                horizontal_rail: if is_horizontal_scrollbar_hovered {
                    hovered_scrollbar
                } else {
                    scrollbar
                },
                gap: None,
                auto_scroll,
            }
        }
        Status::Dragged {
            is_horizontal_scrollbar_dragged,
            is_vertical_scrollbar_dragged,
            ..
        } => {
            let dragged_scrollbar = Rail {
                scroller: Scroller {
                    background: palette.primary.base.color.into(),
                    ..scrollbar.scroller
                },
                ..scrollbar
            };

            Style {
                container: container::Style::default(),
                vertical_rail: if is_vertical_scrollbar_dragged {
                    dragged_scrollbar
                } else {
                    scrollbar
                },
                horizontal_rail: if is_horizontal_scrollbar_dragged {
                    dragged_scrollbar
                } else {
                    scrollbar
                },
                gap: None,
                auto_scroll,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(width: f32, height: f32) -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 0.0,
            width,
            height,
        }
    }

    #[test]
    fn a_wheel_target_eases_by_the_frame_time() {
        let mut offset = Offset::Absolute(0.0);
        let mut target = Offset::Absolute(100.0);
        let mut scrolling = false;
        let mut last_tick = None;
        let start = Instant::now();

        let (changed, animating) = tick_axis(
            &mut offset,
            &mut target,
            &mut scrolling,
            &mut last_tick,
            0.16,
            100.0,
            1000.0,
            start,
        );
        assert!(!changed);
        assert!(animating);

        let later = start + Duration::from_millis(16);
        let (changed, animating) = tick_axis(
            &mut offset,
            &mut target,
            &mut scrolling,
            &mut last_tick,
            0.16,
            100.0,
            1000.0,
            later,
        );
        assert!(changed);
        assert!(animating);

        let Offset::Absolute(value) = offset else {
            panic!("expected an absolute offset");
        };
        let expected = 100.0 * (1.0 - (1.0 - 0.16_f32).powf(0.016 * 60.0));
        assert!((value - expected).abs() < 0.001);
    }

    #[test]
    fn a_trackpad_delta_moves_and_targets_together() {
        let mut state = State::default();
        let direction = Direction::Vertical(Scrollbar::default());
        let bounds = rect(200.0, 300.0);
        let content = rect(200.0, 1000.0);

        state.jump_scroll(direction, Vector::new(0.0, 120.0), bounds, content);

        assert_eq!(state.offset_y, Offset::Absolute(120.0));
        assert_eq!(state.target_y, Offset::Absolute(120.0));
        assert!(!state.scrolling_y);
    }

    #[test]
    fn a_vertical_scrollbar_uses_the_design_geometry() {
        let state = State::default();
        let direction = Direction::Vertical(
            Scrollbar::new()
                .width(6.0)
                .scroller_width(8.0)
                .scroller_hover_width(10.0)
                .scroller_min_length(32.0)
                .cross_inset(8.0)
                .inset_start(8.0)
                .inset_end(8.0),
        );
        let scrollbars = Scrollbars::new(
            &state,
            direction,
            rect(200.0, 300.0),
            rect(200.0, 1000.0),
        );
        let scrollbar = scrollbars.y.expect("a vertical scrollbar");

        assert_eq!(scrollbar.bounds.x, 186.0);
        assert_eq!(scrollbar.bounds.y, 8.0);
        assert_eq!(scrollbar.bounds.width, 6.0);
        assert_eq!(scrollbar.bounds.height, 284.0);

        let scroller = scrollbar.scroller.expect("a scroller");
        assert!((scroller.bounds.x - 186.0).abs() < 0.001);
        assert!((scroller.bounds.width - 8.0).abs() < 0.001);
        assert!((scroller.length - 284.0 * 0.3).abs() < 0.001);
        assert_eq!(scrollbar.hit_bounds.x, 184.0);
        assert_eq!(scrollbar.hit_bounds.width, 10.0);
    }

    #[test]
    fn shrinking_content_clamps_the_offset_and_target() {
        let mut state = State::default();
        state.offset_y = Offset::Absolute(500.0);
        state.target_y = Offset::Absolute(500.0);

        let (changed, animating) = tick_axis(
            &mut state.offset_y,
            &mut state.target_y,
            &mut state.scrolling_y,
            &mut state.last_tick_y,
            0.16,
            300.0,
            400.0,
            Instant::now(),
        );

        assert!(changed);
        assert!(!animating);
        assert_eq!(state.offset_y, Offset::Absolute(100.0));
        assert_eq!(state.target_y, Offset::Absolute(100.0));
    }

    #[test]
    fn a_hidden_scrollbar_still_clips_the_content() {
        let state = State::default();
        let direction = Direction::Vertical(Scrollbar::hidden());
        let scrollbars = Scrollbars::new(
            &state,
            direction,
            rect(200.0, 300.0),
            rect(200.0, 1000.0),
        );

        assert!(scrollbars.active());
        let scrollbar = scrollbars.y.expect("a hidden scrollbar entry");
        assert_eq!(scrollbar.bounds.width, 0.0);
        assert!(scrollbar.scroller.is_none());
    }

    #[test]
    fn a_horizontal_scrollbar_sits_on_the_bottom_with_its_own_insets() {
        let state = State::default();
        let direction = Direction::Horizontal(
            Scrollbar::new()
                .width(6.0)
                .scroller_width(8.0)
                .scroller_hover_width(10.0)
                .scroller_min_length(32.0)
                .cross_inset(4.0)
                .inset_start(8.0)
                .inset_end(8.0),
        );
        let scrollbars = Scrollbars::new(
            &state,
            direction,
            rect(300.0, 200.0),
            rect(1000.0, 200.0),
        );
        let scrollbar = scrollbars.x.expect("a horizontal scrollbar");

        assert_eq!(scrollbar.bounds.x, 8.0);
        assert_eq!(scrollbar.bounds.y, 190.0);
        assert_eq!(scrollbar.bounds.width, 284.0);
        assert_eq!(scrollbar.bounds.height, 6.0);

        let scroller = scrollbar.scroller.expect("a scroller");
        assert!((scroller.bounds.y - 190.0).abs() < 0.001);
        assert!((scroller.bounds.height - 8.0).abs() < 0.001);
        assert_eq!(scrollbar.hit_bounds.y, 188.0);
        assert_eq!(scrollbar.hit_bounds.height, 10.0);
    }
}
