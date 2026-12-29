//! Draw and stack layers of graphical primitives.
use crate::core::renderer::Group;
use crate::core::{Point, Rectangle, Transformation};

/// A layer of graphical primitives.
///
/// Layers normally dictate a set of primitives that are
/// rendered in a specific order.
pub trait Layer: Default {
    /// Creates a new [`Layer`] with the given bounds.
    fn with_bounds(bounds: Rectangle) -> Self;

    /// Returns the current bounds of the [`Layer`].
    fn bounds(&self) -> Rectangle;

    /// Flushes and settles any pending group of primitives in the [`Layer`].
    ///
    /// This will be called when a [`Layer`] is finished. It allows layers to efficiently
    /// record primitives together and defer grouping until the end.
    fn flush(&mut self);

    /// Resizes the [`Layer`] to the given bounds.
    fn resize(&mut self, bounds: Rectangle);

    /// Clears all the layers contents and resets its bounds.
    fn reset(&mut self);

    /// Returns the start level of the [`Layer`].
    ///
    /// A level is a "sublayer" index inside of a [`Layer`].
    ///
    /// A [`Layer`] may draw multiple primitive types in a certain order.
    /// The level represents the lowest index of the primitive types it
    /// contains.
    ///
    /// Two layers A and B can therefore be merged if they have the same bounds,
    /// and the end level of A is lower or equal than the start level of B.
    fn start(&self) -> usize;

    /// Returns the end level of the [`Layer`].
    fn end(&self) -> usize;

    /// Merges a [`Layer`] with the current one.
    fn merge(&mut self, _layer: &mut Self);
}

/// A group of layers recorded in a [`Stack`], composited as one picture with
/// its [`Group`] effect.
#[derive(Debug, Clone, Copy)]
pub struct LayerGroup {
    /// What is done to the group when it is put back onto what was drawn
    /// before it.
    pub effect: Group,
    /// The bounds of the group, already transformed by the [`Transformation`]
    /// that was current when the group was created.
    pub bounds: Rectangle,
    /// The bounds after the group's own transformation, in the same space as
    /// [`bounds`](Self::bounds).
    pub destination: Rectangle,
    /// The group this one is nested in, if any.
    pub parent: Option<usize>,
}

/// A plan of when the groups of a [`Stack`] open and close as its layers are
/// walked in order.
///
/// A group occupies a contiguous range of layers, so it opens right before its
/// first layer and closes once the walk leaves it.
#[derive(Debug, Default)]
pub struct GroupPlan {
    /// One entry per active layer, in layer order.
    pub steps: Vec<GroupStep>,
    /// Groups still open after the last layer, innermost first.
    pub trailing: Vec<usize>,
}

/// The groups that close and open right before a layer is drawn.
#[derive(Debug, Default, Clone)]
pub struct GroupStep {
    /// Groups to close before this layer, innermost first.
    pub closes: Vec<usize>,
    /// Groups to open before this layer, outermost first.
    pub opens: Vec<usize>,
}

/// A stack of layers used for drawing.
#[derive(Debug)]
pub struct Stack<T: Layer> {
    layers: Vec<T>,
    transformations: Vec<Transformation>,
    previous: Vec<usize>,
    current: usize,
    active_count: usize,
    /// Every group recorded this frame, indexed by group id.
    groups: Vec<LayerGroup>,
    /// The group each layer slot belongs to, by slot index.
    layer_groups: Vec<Option<usize>>,
    /// The groups open while recording, innermost last.
    active_groups: Vec<usize>,
    /// For each group scope, whether it actually recorded a group; a group that
    /// changes nothing is elided, and this keeps pushes and pops balanced.
    group_recorded: Vec<bool>,
}

impl<T: Layer> Stack<T> {
    /// Creates a new empty [`Stack`].
    pub fn new() -> Self {
        Self {
            layers: vec![T::default()],
            transformations: vec![Transformation::IDENTITY],
            previous: vec![],
            current: 0,
            active_count: 1,
            groups: Vec::new(),
            layer_groups: vec![None],
            active_groups: Vec::new(),
            group_recorded: Vec::new(),
        }
    }

    /// Returns a mutable reference to the current [`Layer`] of the [`Stack`], together with
    /// the current [`Transformation`].
    #[inline]
    pub fn current_mut(&mut self) -> (&mut T, Transformation) {
        let transformation = self.transformation();

        (&mut self.layers[self.current], transformation)
    }

    /// Returns the current [`Transformation`] of the [`Stack`].
    #[inline]
    pub fn transformation(&self) -> Transformation {
        self.transformations.last().copied().unwrap()
    }

    /// Pushes a new clipping region in the [`Stack`]; creating a new layer in the
    /// process.
    pub fn push_clip(&mut self, bounds: Rectangle) {
        let bounds = bounds * self.transformation();
        // A nested layer is clipped by its parent as well as its own bounds;
        // every layer is drawn with only its own scissor rectangle, so without
        // the intersection an inner `with_layer` would escape the outer clip.
        let bounds = self.layers[self.current]
            .bounds()
            .intersection(&bounds)
            .unwrap_or(Rectangle {
                width: 0.0,
                height: 0.0,
                ..bounds
            });

        self.previous.push(self.current);

        self.current = self.active_count;
        self.active_count += 1;

        let group = self.active_groups.last().copied();

        if self.current == self.layers.len() {
            self.layers.push(T::with_bounds(bounds));
            self.layer_groups.push(group);
        } else {
            self.layers[self.current].resize(bounds);
            self.layer_groups[self.current] = group;
        }
    }

    /// Starts a group of layers in the [`Stack`]: every layer drawn until
    /// [`pop_group`] belongs to it, so a renderer can composite them as one
    /// picture with the group's [`Group`] effect.
    ///
    /// The group clips its contents to `bounds`, like [`push_clip`].
    ///
    /// [`pop_group`]: Self::pop_group
    /// [`push_clip`]: Self::push_clip
    pub fn push_group(&mut self, effect: Group, bounds: Rectangle) {
        if effect.is_noop() {
            self.group_recorded.push(false);
            return;
        }

        let parent = self.active_groups.last().copied();
        let id = self.groups.len();
        let current_transform = self.transformation();
        let transformed = bounds * current_transform;
        let effect = if effect.transform != Transformation::IDENTITY
            && current_transform != Transformation::IDENTITY
        {
            Group {
                transform: current_transform
                    * effect.transform
                    * current_transform.inverse(),
                ..effect
            }
        } else {
            effect
        };
        let destination = if effect.transform == Transformation::IDENTITY {
            transformed
        } else {
            transformed_bounds(transformed, effect.transform)
        };

        self.groups.push(LayerGroup {
            effect,
            bounds: transformed,
            destination,
            parent,
        });

        // The group has to be active before the clip, so that the layer the
        // clip creates belongs to it.
        self.active_groups.push(id);
        // `push_clip` applies the current transformation itself, so pass the
        // original bounds rather than the already-transformed copy.
        self.push_clip(bounds);
        self.group_recorded.push(true);
    }

    /// Ends the current group of layers, if it recorded one.
    pub fn pop_group(&mut self) {
        if self.group_recorded.pop() == Some(true) {
            self.pop_clip();
            let _ = self.active_groups.pop();
        }
    }

    /// Pops the current clipping region from the [`Stack`] and restores the previous one.
    ///
    /// The current layer will be recorded for drawing.
    pub fn pop_clip(&mut self) {
        self.flush();

        self.current = self.previous.pop().unwrap();
    }

    /// Pushes a new [`Transformation`] in the [`Stack`].
    ///
    /// Future drawing operations will be affected by this new [`Transformation`] until
    /// it is popped using [`pop_transformation`].
    ///
    /// [`pop_transformation`]: Self::pop_transformation
    pub fn push_transformation(&mut self, transformation: Transformation) {
        self.transformations
            .push(self.transformation() * transformation);
    }

    /// Pops the current [`Transformation`] in the [`Stack`].
    pub fn pop_transformation(&mut self) {
        let _ = self.transformations.pop();
    }

    /// Returns an iterator over immutable references to the layers in the [`Stack`].
    pub fn iter(&self) -> impl Iterator<Item = &T> {
        self.layers[..self.active_count].iter()
    }

    /// Returns the slice of layers in the [`Stack`].
    pub fn as_slice(&self) -> &[T] {
        &self.layers[..self.active_count]
    }

    /// Flushes and settles any primitives in the [`Stack`].
    pub fn flush(&mut self) {
        self.layers[self.current].flush();
    }

    /// Performs layer merging wherever possible.
    ///
    /// Flushes and settles any primitives in the [`Stack`].
    pub fn merge(&mut self) {
        self.flush();

        // These are the layers left to process
        let mut left = self.active_count;

        // There must be at least 2 or more layers to merge
        while left > 1 {
            // We set our target as the topmost layer left to process
            let mut current = left - 1;
            let mut target = &self.layers[current];
            let mut target_start = target.start();
            let mut target_index = current;

            // We scan downwards for a contiguous block of mergeable layer candidates
            while current > 0 {
                let candidate = &self.layers[current - 1];
                let start = candidate.start();
                let end = candidate.end();

                // We skip empty layers
                if end == 0 {
                    current -= 1;
                    continue;
                }

                // Candidate can be merged if primitive sublayers do not overlap with
                // previous targets, the clipping bounds match and both layers
                // belong to the same group
                if end > target_start
                    || candidate.bounds() != target.bounds()
                    || self.layer_groups[current]
                        != self.layer_groups[target_index]
                {
                    break;
                }

                // Candidate is not empty and can be merged into
                target = candidate;
                target_start = start;
                target_index = current;
                current -= 1;
            }

            // We merge all the layers scanned into the target
            //
            // Since we use `target_index` instead of `current`, we
            // deliberately avoid merging into empty layers.
            //
            // If no candidates were mergeable, this is a no-op.
            let (head, tail) = self.layers.split_at_mut(target_index + 1);
            let layer = &mut head[target_index];

            for middle in &mut tail[0..left - target_index - 1] {
                layer.merge(middle);
            }

            // Empty layers found after the target can be skipped
            left = current;
        }
    }

    /// Clears the layers of the [`Stack`], allowing reuse.
    ///
    /// It resizes the base layer bounds to the `new_bounds`.
    ///
    /// This will normally keep layer allocations for future drawing operations.
    pub fn reset(&mut self, new_bounds: Rectangle) {
        for layer in self.layers[..self.active_count].iter_mut() {
            layer.reset();
        }

        self.layers[0].resize(new_bounds);
        self.current = 0;
        self.active_count = 1;
        self.previous.clear();

        self.groups.clear();
        self.active_groups.clear();
        self.group_recorded.clear();
        if let Some(first) = self.layer_groups.first_mut() {
            *first = None;
        }
    }

    /// The groups recorded this frame, indexed by group id.
    pub fn groups(&self) -> &[LayerGroup] {
        &self.groups
    }

    /// Whether any group was recorded this frame.
    pub fn has_groups(&self) -> bool {
        !self.groups.is_empty()
    }

    /// The chain of groups a group belongs to, outermost first.
    fn group_chain(&self, group: usize) -> Vec<usize> {
        let mut chain = Vec::new();
        let mut current = Some(group);

        while let Some(id) = current {
            chain.push(id);
            current = self.groups[id].parent;
        }

        chain.reverse();
        chain
    }

    /// Walks the active layers and says which groups open and close before each
    /// of them.
    pub fn group_plan(&self) -> GroupPlan {
        let mut plan = GroupPlan::default();

        if self.groups.is_empty() {
            plan.steps
                .resize_with(self.active_count, GroupStep::default);
            return plan;
        }

        let mut previous: Vec<usize> = Vec::new();

        for index in 0..self.active_count {
            let chain = match self.layer_groups[index] {
                Some(group) => self.group_chain(group),
                None => Vec::new(),
            };

            let common = previous
                .iter()
                .zip(chain.iter())
                .take_while(|(a, b)| a == b)
                .count();

            plan.steps.push(GroupStep {
                closes: previous[common..].iter().rev().copied().collect(),
                opens: chain[common..].to_vec(),
            });

            previous = chain;
        }

        plan.trailing = previous.iter().rev().copied().collect();
        plan
    }
}

impl<T: Layer> Default for Stack<T> {
    fn default() -> Self {
        Self::new()
    }
}

fn transformed_bounds(
    bounds: Rectangle,
    transformation: Transformation,
) -> Rectangle {
    let corners = [
        Point::new(bounds.x, bounds.y),
        Point::new(bounds.x + bounds.width, bounds.y),
        Point::new(bounds.x, bounds.y + bounds.height),
        Point::new(bounds.x + bounds.width, bounds.y + bounds.height),
    ]
    .map(|point| point * transformation);

    let min_x = corners
        .iter()
        .map(|point| point.x)
        .fold(f32::INFINITY, f32::min);
    let min_y = corners
        .iter()
        .map(|point| point.y)
        .fold(f32::INFINITY, f32::min);
    let max_x = corners
        .iter()
        .map(|point| point.x)
        .fold(f32::NEG_INFINITY, f32::max);
    let max_y = corners
        .iter()
        .map(|point| point.y)
        .fold(f32::NEG_INFINITY, f32::max);

    Rectangle {
        x: min_x,
        y: min_y,
        width: max_x - min_x,
        height: max_y - min_y,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Size;

    #[derive(Debug, Default)]
    struct TestLayer {
        bounds: Rectangle,
    }

    impl Layer for TestLayer {
        fn with_bounds(bounds: Rectangle) -> Self {
            Self { bounds }
        }

        fn bounds(&self) -> Rectangle {
            self.bounds
        }

        fn flush(&mut self) {}

        fn resize(&mut self, bounds: Rectangle) {
            self.bounds = bounds;
        }

        fn reset(&mut self) {
            self.bounds = Rectangle::default();
        }

        fn start(&self) -> usize {
            0
        }

        fn end(&self) -> usize {
            0
        }

        fn merge(&mut self, _layer: &mut Self) {}
    }

    #[test]
    fn push_group_transforms_clip_bounds_once() {
        let mut stack = Stack::<TestLayer>::new();
        let viewport = Rectangle::with_size(Size::new(800.0, 600.0));
        stack.reset(viewport);

        stack.push_transformation(Transformation::translate(0.0, -150.0));
        stack.push_group(
            Group::opacity(0.5),
            Rectangle::new(Point::new(40.0, 300.0), Size::new(200.0, 120.0)),
        );

        let expected =
            Rectangle::new(Point::new(40.0, 150.0), Size::new(200.0, 120.0));
        assert_eq!(stack.groups()[0].bounds, expected);
        assert_eq!(stack.groups()[0].destination, expected);
        assert_eq!(stack.current_mut().0.bounds(), expected);

        stack.pop_group();
        stack.pop_transformation();
    }
}
