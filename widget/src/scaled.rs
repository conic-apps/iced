//! Scales an element about its own center, optionally shifting it inside the
//! scaled box.
//!
//! Primitives are drawn through
//! [`Renderer::with_transformation`](crate::core::Renderer::with_transformation)
//! with a translation-scale-translation product. The wrapper forwards every
//! other part of the widget protocol to the content, so hit-testing, focus and
//! scrolling keep working unchanged.

use crate::core::layout::{self, Layout};
use crate::core::renderer;
use crate::core::widget::{Operation, Tree, tree};
use crate::core::{Clipboard, Shell, Widget};
use crate::core::{
    Element, Event, Length, Rectangle, Size, Transformation, Vector, mouse,
};

/// Draws `content` scaled about its center.
pub struct Scaled<'a, Message, Theme, Renderer>
where
    Renderer: crate::core::Renderer,
{
    content: Element<'a, Message, Theme, Renderer>,
    scale: f32,
    /// A translation applied inside the scale, for content drawn larger than
    /// its box that needs to move without showing an edge.
    shift: Vector,
}

impl<'a, Message, Theme, Renderer> Scaled<'a, Message, Theme, Renderer>
where
    Renderer: crate::core::Renderer,
{
    /// Wraps `content` scaled by `scale` about its center.
    pub fn new(
        content: impl Into<Element<'a, Message, Theme, Renderer>>,
        scale: f32,
    ) -> Self {
        Self {
            content: content.into(),
            scale,
            shift: Vector::ZERO,
        }
    }

    /// Offsets the content inside the scaled box.
    pub fn shift(mut self, shift: (f32, f32)) -> Self {
        self.shift = Vector::new(shift.0, shift.1);

        self
    }
}

impl<Message, Theme, Renderer> Widget<Message, Theme, Renderer>
    for Scaled<'_, Message, Theme, Renderer>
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
        // The content's tree is this widget's tree: `tag`, `state` and `children`
        // all come from the content, so layout has to be handed the same node.
        // Reaching into `tree.children[0]` would pass the content's own child to it
        // and index past the end whenever the content has none.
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
        if self.scale == 1.0 && self.shift == Vector::ZERO {
            self.content
                .as_widget()
                .draw(tree, renderer, theme, style, layout, cursor, viewport);

            return;
        }

        let bounds = layout.bounds();
        let center = bounds.center();

        // Scale about the center: the two translations move the center to the
        // origin and back, so the content grows or shrinks in place.
        let transformation = Transformation::translate(
            center.x + self.shift.x,
            center.y + self.shift.y,
        ) * Transformation::scale(self.scale)
            * Transformation::translate(-center.x, -center.y);

        renderer.with_transformation(transformation, |renderer| {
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
        translation: Vector,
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

impl<'a, Message, Theme, Renderer> From<Scaled<'a, Message, Theme, Renderer>>
    for Element<'a, Message, Theme, Renderer>
where
    Message: 'a,
    Theme: 'a,
    Renderer: crate::core::Renderer + 'a,
{
    fn from(scaled: Scaled<'a, Message, Theme, Renderer>) -> Self {
        Self::new(scaled)
    }
}
