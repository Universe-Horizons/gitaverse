//! Undo and redo: a list of reversible edits of a [`Drawing`].
//!
//! Strokes are vector data, so an edit is small (a stroke's points, a layer's name); the
//! history keeps every edit of the session until its estimated size passes a budget, then
//! forgets the oldest ones. Consecutive changes of one layer's opacity merge into one edit, so
//! dragging a slider is one undo step.

use std::collections::VecDeque;

use crate::model::{Drawing, Layer, Stroke};

/// The default memory budget of the undo history (64 MiB).
pub const DEFAULT_BUDGET: usize = 64 * 1024 * 1024;

/// One reversible change.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// Strokes appended to a layer (a symmetric stroke appends two).
    AddStrokes {
        /// The layer.
        layer: usize,
        /// The strokes, in order.
        strokes: Vec<Stroke>,
    },
    /// A layer inserted at `index`.
    AddLayer {
        /// Its position.
        index: usize,
        /// The layer.
        layer: Layer,
    },
    /// The layer at `index` removed.
    DeleteLayer {
        /// Its position.
        index: usize,
        /// The layer.
        layer: Layer,
    },
    /// A layer moved from `from` to `to`.
    MoveLayer {
        /// The old position.
        from: usize,
        /// The new position.
        to: usize,
    },
    /// A layer renamed.
    RenameLayer {
        /// The layer.
        index: usize,
        /// The old name.
        before: String,
        /// The new name.
        after: String,
    },
    /// A layer's opacity changed.
    LayerOpacity {
        /// The layer.
        index: usize,
        /// The old opacity.
        before: f32,
        /// The new opacity.
        after: f32,
    },
    /// A layer shown or hidden.
    LayerVisible {
        /// The layer.
        index: usize,
        /// The new visibility.
        visible: bool,
    },
    /// The whole drawing replaced (a version restored from the history).
    Replace {
        /// The drawing before.
        before: Box<Drawing>,
        /// The drawing after.
        after: Box<Drawing>,
    },
}

fn drawing_bytes(d: &Drawing) -> usize {
    size_of::<Drawing>() + d.layers.iter().map(Layer::heap_bytes).sum::<usize>()
}

/// What an applied or reverted edit touched, for the layer cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touched {
    /// The pixels of one layer.
    Layer(usize),
    /// The layer stack (order, count): everything is re-composited.
    Stack,
    /// Only a property the compositor applies (opacity, visibility) of one layer.
    Composite(usize),
}

impl Edit {
    /// Applies the edit (forward).
    pub fn apply(&self, d: &mut Drawing) -> Touched {
        match self {
            Self::AddStrokes { layer, strokes } => {
                if let Some(l) = d.layers.get_mut(*layer) {
                    l.strokes.extend(strokes.iter().cloned());
                }
                Touched::Layer(*layer)
            }
            Self::AddLayer { index, layer } => {
                d.layers.insert((*index).min(d.layers.len()), layer.clone());
                Touched::Stack
            }
            Self::DeleteLayer { index, .. } => {
                if *index < d.layers.len() {
                    d.layers.remove(*index);
                }
                Touched::Stack
            }
            Self::MoveLayer { from, to } => {
                move_item(&mut d.layers, *from, *to);
                Touched::Stack
            }
            Self::RenameLayer { index, after, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.name.clone_from(after);
                }
                Touched::Composite(*index)
            }
            Self::LayerOpacity { index, after, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.opacity = *after;
                }
                Touched::Composite(*index)
            }
            Self::LayerVisible { index, visible } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.visible = *visible;
                }
                Touched::Composite(*index)
            }
            Self::Replace { after, .. } => {
                d.clone_from(after);
                Touched::Stack
            }
        }
    }

    /// Reverts the edit (backward).
    pub fn revert(&self, d: &mut Drawing) -> Touched {
        match self {
            Self::AddStrokes { layer, strokes } => {
                if let Some(l) = d.layers.get_mut(*layer) {
                    let keep = l.strokes.len().saturating_sub(strokes.len());
                    l.strokes.truncate(keep);
                }
                Touched::Layer(*layer)
            }
            Self::AddLayer { index, .. } => {
                if *index < d.layers.len() {
                    d.layers.remove(*index);
                }
                Touched::Stack
            }
            Self::DeleteLayer { index, layer } => {
                d.layers.insert((*index).min(d.layers.len()), layer.clone());
                Touched::Stack
            }
            Self::MoveLayer { from, to } => {
                move_item(&mut d.layers, *to, *from);
                Touched::Stack
            }
            Self::RenameLayer { index, before, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.name.clone_from(before);
                }
                Touched::Composite(*index)
            }
            Self::LayerOpacity { index, before, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.opacity = *before;
                }
                Touched::Composite(*index)
            }
            Self::LayerVisible { index, visible } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.visible = !*visible;
                }
                Touched::Composite(*index)
            }
            Self::Replace { before, .. } => {
                d.clone_from(before);
                Touched::Stack
            }
        }
    }

    /// An estimate of the bytes the edit holds.
    pub fn heap_bytes(&self) -> usize {
        size_of::<Self>()
            + match self {
                Self::AddStrokes { strokes, .. } => strokes
                    .iter()
                    .map(|s| size_of::<Stroke>() + s.heap_bytes())
                    .sum(),
                Self::AddLayer { layer, .. } | Self::DeleteLayer { layer, .. } => {
                    layer.heap_bytes()
                }
                Self::RenameLayer { before, after, .. } => before.capacity() + after.capacity(),
                Self::Replace { before, after } => drawing_bytes(before) + drawing_bytes(after),
                Self::MoveLayer { .. } | Self::LayerOpacity { .. } | Self::LayerVisible { .. } => 0,
            }
    }
}

/// Moves `v[from]` to position `to`.
pub fn move_item<T>(v: &mut Vec<T>, from: usize, to: usize) {
    if from >= v.len() || to >= v.len() || from == to {
        return;
    }
    let item = v.remove(from);
    v.insert(to, item);
}

/// The undo and redo stacks.
#[derive(Debug, Clone)]
pub struct History {
    undo: VecDeque<Edit>,
    redo: Vec<Edit>,
    bytes: usize,
    budget: usize,
    /// Edits forgotten because of the budget.
    dropped: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::with_budget(DEFAULT_BUDGET)
    }
}

impl History {
    /// An empty history that keeps at most about `budget` bytes of edits.
    pub fn with_budget(budget: usize) -> Self {
        Self {
            undo: VecDeque::new(),
            redo: Vec::new(),
            bytes: 0,
            budget,
            dropped: 0,
        }
    }

    /// Records an edit already applied to the drawing; clears the redo stack.
    pub fn push(&mut self, edit: Edit) {
        self.clear_redo();
        if let (
            Some(Edit::LayerOpacity {
                index: last, after, ..
            }),
            Edit::LayerOpacity {
                index,
                after: new_after,
                ..
            },
        ) = (self.undo.back_mut(), &edit)
            && *last == *index
        {
            *after = *new_after;
            return;
        }
        self.bytes += edit.heap_bytes();
        self.undo.push_back(edit);
        while self.bytes > self.budget && self.undo.len() > 1 {
            if let Some(old) = self.undo.pop_front() {
                self.bytes = self.bytes.saturating_sub(old.heap_bytes());
                self.dropped += 1;
            }
        }
    }

    fn clear_redo(&mut self) {
        for e in self.redo.drain(..) {
            self.bytes = self.bytes.saturating_sub(e.heap_bytes());
        }
    }

    /// Reverts the last edit; `None` when there is nothing to undo.
    pub fn undo(&mut self, d: &mut Drawing) -> Option<Touched> {
        let edit = self.undo.pop_back()?;
        let touched = edit.revert(d);
        self.redo.push(edit);
        Some(touched)
    }

    /// Re-applies the last undone edit; `None` when there is nothing to redo.
    pub fn redo(&mut self, d: &mut Drawing) -> Option<Touched> {
        let edit = self.redo.pop()?;
        let touched = edit.apply(d);
        self.undo.push_back(edit);
        Some(touched)
    }

    /// Whether there is an edit to undo.
    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    /// Whether there is an edit to redo.
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// The estimated bytes held by both stacks.
    pub fn bytes(&self) -> usize {
        self.bytes
    }

    /// The number of edits that can be undone.
    pub fn undo_len(&self) -> usize {
        self.undo.len()
    }

    /// Edits forgotten because of the budget.
    pub fn dropped(&self) -> usize {
        self.dropped
    }
}

#[cfg(test)]
#[allow(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::unchecked_time_subtraction,
    clippy::float_cmp,
    clippy::assert_is_empty,
    reason = "test data"
)]
mod tests {
    use super::*;
    use crate::model::{BrushKind, Rgb8, StrokePoint};

    fn stroke(n: usize) -> Stroke {
        Stroke {
            brush: BrushKind::Ink,
            color: Rgb8::BLACK,
            size: 2.0,
            opacity: 1.0,
            points: (0..n)
                .map(|i| StrokePoint::new(i as f32, 0.0, 1.0))
                .collect(),
            fill: None,
            dynamics: None,
        }
    }

    fn apply(h: &mut History, d: &mut Drawing, e: Edit) {
        e.apply(d);
        h.push(e);
    }

    #[test]
    fn undo_redo_strokes_and_layers() {
        let mut d = Drawing::new(10, 10);
        let mut h = History::default();
        let original = d.clone();
        apply(
            &mut h,
            &mut d,
            Edit::AddStrokes {
                layer: 0,
                strokes: vec![stroke(3), stroke(2)],
            },
        );
        apply(
            &mut h,
            &mut d,
            Edit::AddLayer {
                index: 1,
                layer: Layer::new("Top"),
            },
        );
        apply(&mut h, &mut d, Edit::MoveLayer { from: 1, to: 0 });
        apply(
            &mut h,
            &mut d,
            Edit::RenameLayer {
                index: 0,
                before: "Top".into(),
                after: "Sky".into(),
            },
        );
        apply(
            &mut h,
            &mut d,
            Edit::LayerVisible {
                index: 0,
                visible: false,
            },
        );
        let edited = d.clone();
        assert_eq!(d.layers[0].name, "Sky");
        assert!(!d.layers[0].visible);
        assert_eq!(d.layers[1].strokes.len(), 2);
        while h.undo(&mut d).is_some() {}
        assert_eq!(d, original);
        assert!(!h.can_undo());
        while h.redo(&mut d).is_some() {}
        assert_eq!(d, edited);
        // A new edit after an undo clears the redo stack.
        h.undo(&mut d);
        let top = d.layers[1].clone();
        apply(
            &mut h,
            &mut d,
            Edit::DeleteLayer {
                index: 1,
                layer: top,
            },
        );
        assert!(!h.can_redo());
        assert_eq!(d.layers.len(), 1);
        h.undo(&mut d);
        assert_eq!(d.layers.len(), 2);
        assert_eq!(d.layers[1].strokes.len(), 2);
    }

    #[test]
    fn opacity_drags_merge_into_one_step() {
        let mut d = Drawing::new(10, 10);
        let mut h = History::default();
        for (before, after) in [(1.0, 0.9), (0.9, 0.7), (0.7, 0.4)] {
            apply(
                &mut h,
                &mut d,
                Edit::LayerOpacity {
                    index: 0,
                    before,
                    after,
                },
            );
        }
        assert_eq!(h.undo_len(), 1);
        assert_eq!(d.layers[0].opacity, 0.4);
        h.undo(&mut d);
        assert_eq!(d.layers[0].opacity, 1.0);
    }

    #[test]
    fn the_budget_forgets_the_oldest_edits() {
        let mut d = Drawing::new(10, 10);
        let one = Edit::AddStrokes {
            layer: 0,
            strokes: vec![stroke(100)],
        }
        .heap_bytes();
        let mut h = History::with_budget(one * 10);
        for _ in 0..25 {
            apply(
                &mut h,
                &mut d,
                Edit::AddStrokes {
                    layer: 0,
                    strokes: vec![stroke(100)],
                },
            );
        }
        assert!(h.bytes() <= one * 10);
        assert_eq!(h.undo_len(), 10);
        assert_eq!(h.dropped(), 15);
        while h.undo(&mut d).is_some() {}
        // The forgotten strokes stay in the drawing.
        assert_eq!(d.layers[0].strokes.len(), 15);
    }

    #[test]
    fn move_item_ignores_out_of_range() {
        let mut v = vec![1, 2, 3];
        move_item(&mut v, 0, 2);
        assert_eq!(v, [2, 3, 1]);
        move_item(&mut v, 5, 0);
        assert_eq!(v, [2, 3, 1]);
    }
}
