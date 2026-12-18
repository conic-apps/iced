//! A subtree drawn at an opacity and cut to its own rounded corners.
//!
//! The content is drawn in a [`renderer::Group`], which the patched renderer
//! flattens into a texture of its own and puts back once, so overlapping
//! primitives fade together instead of individually.
//!
//! The wrapper forwards every other part of the widget protocol to the content,
//! like [`Scaled`](crate::scaled::Scaled), so hit-testing and focus keep
//! working unchanged.

use crate::core::border::Radius;
use crate::core::layout::{self, Layout};
use crate::core::renderer;
use crate::core::widget::{Operation, Tree, tree};
use crate::core::{Clipboard, Shell, Widget};
use crate::core::{Element, Event, Length, Rectangle, Size, mouse};

/// Draws `content` at `opacity`, from `0.0` to `1.0`.
pub struct Faded<'a, Message, Theme, Renderer>
where
    Renderer: crate::core::Renderer,
{
    content: Element<'a, Message, Theme, Renderer>,
    opacity: f32,
    radius: Radius,
    /// Room left around the content's bounds, in logical pixels, for a shadow
    /// or a glow that draws outside them: a group cuts what is drawn past its
    /// bounds, and a widget's bounds are where its layout ended.
    margin: f32,
}

impl<'a, Message, Theme, Renderer> Faded<'a, Message, Theme, Renderer>
where
    Renderer: crate::core::Renderer,
{
    /// Wraps `content` at `opacity`, from `0.0` to `1.0`.
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        opacity: f32,
    ) -> Self {
        Self {
            content: content.into(),
            opacity,
            radius: Radius::default(),
            margin: 0.0,
        }
    }

    /// Cuts the subtree to corners this round.
    pub fn radius(mut self, radius: impl Into<Radius>) -> Self {
        self.radius = radius.into();

        self
    }

    /// Leaves `margin` pixels of room around the content, for what it draws
    /// outside its own bounds.
    pub fn margin(mut self, margin: f32) -> Self {
        self.margin = margin;

        self
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Faded<'_, Message, Theme, Renderer>
where
    Renderer: crate::core::Renderer,
{
    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        // The content's tree is this widget's tree, so layout gets the same node
        // `Scaled` hands over: a fresh one would have no children for the content.
        self.content.as_widget_mut().layout(tree, renderer, limits)
    }

    fn tag(&self) -> tree::Tag {
        self.content.as_widget().tag()
    }

    fn state(&self) -> tree::State {
        self.content.as_widget().state()
    }

    fn children(&self) -> Vec<Tree> {
        self.content.as_widget().children()
    }

    fn diff(&self, tree: &mut Tree) {
        self.content.as_widget().diff(tree);
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        self.content
            .as_widget_mut()
            .operate(tree, layout, renderer, operation);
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
        viewport: &Rectangle,
    ) {
        self.content.as_widget_mut().update(
            tree, event, layout, cursor, renderer, clipboard, shell, viewport,
        );
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        self.content
            .as_widget()
            .mouse_interaction(tree, layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        if self.opacity <= 0.0 {
            return;
        }

        if self.opacity >= 1.0 && self.radius == Radius::default() {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);

            return;
        }

        let bounds = layout.bounds();
        let bounds = if self.margin > 0.0 {
            Rectangle {
                x: bounds.x - self.margin,
                y: bounds.y - self.margin,
                width: bounds.width + self.margin * 2.0,
                height: bounds.height + self.margin * 2.0,
            }
        } else {
            bounds
        };

        let group = renderer::Group::opacity(self.opacity).radius(self.radius);

        renderer.with_group(bounds, group, |renderer| {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);
        });
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: crate::core::Vector,
    ) -> Option<crate::core::overlay::Element<'b, Message, Theme, Renderer>>
    {
        self.content.as_widget_mut().overlay(
            tree,
            layout,
            renderer,
            viewport,
            translation,
        )
    }
}

impl<'a, Message, Theme, Renderer> From<Faded<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: crate::core::Renderer + 'a,
{
    fn from(faded: Faded<'a, Message, Theme, Renderer>) -> Self {
        Self::new(faded)
    }
}
