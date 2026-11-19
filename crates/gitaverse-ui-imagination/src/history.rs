//! Undo and redo: a list of reversible edits of a [`Notebook`].
//!
//! Strokes are vector data, so an edit is small (a stroke's points, a layer's name); the
//! history keeps every edit of the session until its estimated size passes a budget, then
//! forgets the oldest ones. Consecutive changes of one layer's (or group's) opacity on one page
//! merge into one edit, so dragging a slider is one undo step.
//!
//! There is one linear history per notebook: an edit of a page's canvas is a [`PageEdit`]
//! wrapped in [`Edit::Page`] with the page's index, and adding, deleting, moving, renaming and
//! replacing pages are edits too. Applying or reverting tells the editor which page the edit
//! touched ([`Applied::page`]), so undoing a stroke drawn on another page shows that page.

use std::collections::VecDeque;

use crate::model::{Drawing, Group, GroupId, Layer, Notebook, Page, Stroke};

/// The default memory budget of the undo history (64 MiB).
pub const DEFAULT_BUDGET: usize = 64 * 1024 * 1024;

/// One reversible change of a page's canvas.
#[derive(Debug, Clone, PartialEq)]
pub enum PageEdit {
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
    /// A layer locked or unlocked.
    LayerLocked {
        /// The layer.
        index: usize,
        /// The new state.
        locked: bool,
    },
    /// A layer moved into, out of or between groups (its position is unchanged).
    SetLayerGroup {
        /// The layer.
        index: usize,
        /// The old group.
        before: Option<GroupId>,
        /// The new group.
        after: Option<GroupId>,
    },
    /// A layer replaced as a whole (merge down).
    ReplaceLayer {
        /// The layer.
        index: usize,
        /// The layer before.
        before: Box<Layer>,
        /// The layer after.
        after: Box<Layer>,
    },
    /// A group added (kept sorted by id).
    AddGroup {
        /// The group.
        group: Group,
    },
    /// A group removed.
    DeleteGroup {
        /// The group as it was.
        group: Group,
    },
    /// A group renamed.
    RenameGroup {
        /// The group.
        id: GroupId,
        /// The old name.
        before: String,
        /// The new name.
        after: String,
    },
    /// A group's opacity changed.
    GroupOpacity {
        /// The group.
        id: GroupId,
        /// The old opacity.
        before: f32,
        /// The new opacity.
        after: f32,
    },
    /// A group shown or hidden.
    GroupVisible {
        /// The group.
        id: GroupId,
        /// The new visibility.
        visible: bool,
    },
    /// A group moved into, out of or between groups.
    SetGroupParent {
        /// The group.
        id: GroupId,
        /// The old parent.
        before: Option<GroupId>,
        /// The new parent.
        after: Option<GroupId>,
    },
    /// Several edits as one step: applied in order, reverted in reverse.
    Batch(Vec<PageEdit>),
}

/// What an applied or reverted edit touched, for the layer cache.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Touched {
    /// The pixels of one layer.
    Layer(usize),
    /// The layer stack (order, count, groups): everything is re-composited.
    Stack,
    /// Only a property the compositor applies (opacity, visibility) of one layer.
    Composite(usize),
    /// Names or the lock: no pixel changed.
    Meta,
    /// The page list or a whole page changed: the current page is drawn again.
    Pages,
}

/// What [`Edit::apply`] or [`Edit::revert`] did: the page to show (`None`: keep the current
/// one, clamped) and what changed on it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Applied {
    /// The page the edit touched.
    pub page: Option<usize>,
    /// What changed.
    pub touched: Touched,
}

fn insert_group(d: &mut Drawing, group: &Group) {
    let at = d.groups.partition_point(|g| g.id < group.id);
    d.groups.insert(at, group.clone());
}

fn remove_group(d: &mut Drawing, id: GroupId) {
    d.groups.retain(|g| g.id != id);
}

impl PageEdit {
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
                Touched::Meta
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
            Self::LayerLocked { index, locked } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.locked = *locked;
                }
                Touched::Meta
            }
            Self::SetLayerGroup { index, after, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.group = *after;
                }
                Touched::Stack
            }
            Self::ReplaceLayer { index, after, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.clone_from(after);
                }
                Touched::Stack
            }
            Self::AddGroup { group } => {
                insert_group(d, group);
                Touched::Stack
            }
            Self::DeleteGroup { group } => {
                remove_group(d, group.id);
                Touched::Stack
            }
            Self::RenameGroup { id, after, .. } => {
                if let Some(g) = d.group_mut(*id) {
                    g.name.clone_from(after);
                }
                Touched::Meta
            }
            Self::GroupOpacity { id, after, .. } => {
                if let Some(g) = d.group_mut(*id) {
                    g.opacity = *after;
                }
                Touched::Stack
            }
            Self::GroupVisible { id, visible } => {
                if let Some(g) = d.group_mut(*id) {
                    g.visible = *visible;
                }
                Touched::Stack
            }
            Self::SetGroupParent { id, after, .. } => {
                if let Some(g) = d.group_mut(*id) {
                    g.parent = *after;
                }
                Touched::Stack
            }
            Self::Batch(edits) => {
                let mut all_meta = true;
                for e in edits {
                    all_meta &= e.apply(d) == Touched::Meta;
                }
                if all_meta {
                    Touched::Meta
                } else {
                    Touched::Stack
                }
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
                Touched::Meta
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
            Self::LayerLocked { index, locked } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.locked = !*locked;
                }
                Touched::Meta
            }
            Self::SetLayerGroup { index, before, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.group = *before;
                }
                Touched::Stack
            }
            Self::ReplaceLayer { index, before, .. } => {
                if let Some(l) = d.layers.get_mut(*index) {
                    l.clone_from(before);
                }
                Touched::Stack
            }
            Self::AddGroup { group } => {
                remove_group(d, group.id);
                Touched::Stack
            }
            Self::DeleteGroup { group } => {
                insert_group(d, group);
                Touched::Stack
            }
            Self::RenameGroup { id, before, .. } => {
                if let Some(g) = d.group_mut(*id) {
                    g.name.clone_from(before);
                }
                Touched::Meta
            }
            Self::GroupOpacity { id, before, .. } => {
                if let Some(g) = d.group_mut(*id) {
                    g.opacity = *before;
                }
                Touched::Stack
            }
            Self::GroupVisible { id, visible } => {
                if let Some(g) = d.group_mut(*id) {
                    g.visible = !*visible;
                }
                Touched::Stack
            }
            Self::SetGroupParent { id, before, .. } => {
                if let Some(g) = d.group_mut(*id) {
                    g.parent = *before;
                }
                Touched::Stack
            }
            Self::Batch(edits) => {
                let mut all_meta = true;
                for e in edits.iter().rev() {
                    all_meta &= e.revert(d) == Touched::Meta;
                }
                if all_meta {
                    Touched::Meta
                } else {
                    Touched::Stack
                }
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
                Self::ReplaceLayer { before, after, .. } => {
                    2 * size_of::<Layer>() + before.heap_bytes() + after.heap_bytes()
                }
                Self::RenameLayer { before, after, .. }
                | Self::RenameGroup { before, after, .. } => before.capacity() + after.capacity(),
                Self::AddGroup { group } | Self::DeleteGroup { group } => group.name.capacity(),
                Self::Batch(edits) => {
                    edits.capacity() * size_of::<Self>()
                        + edits.iter().map(Self::heap_bytes).sum::<usize>()
                }
                Self::MoveLayer { .. }
                | Self::LayerOpacity { .. }
                | Self::LayerVisible { .. }
                | Self::LayerLocked { .. }
                | Self::SetLayerGroup { .. }
                | Self::GroupOpacity { .. }
                | Self::GroupVisible { .. }
                | Self::SetGroupParent { .. } => 0,
            }
    }
}

/// One reversible change of a notebook.
#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    /// A change of one page's canvas.
    Page {
        /// The page's index.
        page: usize,
        /// The change.
        edit: PageEdit,
    },
    /// A page inserted at `index`.
    AddPage {
        /// Its position.
        index: usize,
        /// The page.
        page: Box<Page>,
    },
    /// The page at `index` removed.
    DeletePage {
        /// Its position.
        index: usize,
        /// The page.
        page: Box<Page>,
    },
    /// A page moved from `from` to `to`.
    MovePage {
        /// The old position.
        from: usize,
        /// The new position.
        to: usize,
    },
    /// A page renamed.
    RenamePage {
        /// The page.
        index: usize,
        /// The old name.
        before: String,
        /// The new name.
        after: String,
    },
    /// One page replaced (a page restored from the history).
    ReplacePage {
        /// The page.
        index: usize,
        /// The page before.
        before: Box<Page>,
        /// The page after.
        after: Box<Page>,
    },
    /// The whole notebook replaced (a version restored from the history).
    Replace {
        /// The notebook before.
        before: Box<Notebook>,
        /// The notebook after.
        after: Box<Notebook>,
    },
}

/// The page shown after a page at `index` went away from a notebook of `len` pages.
fn after_removal(index: usize, len: usize) -> usize {
    index.saturating_sub(1).min(len.saturating_sub(1))
}

fn page_applied(page: usize, touched: Touched) -> Applied {
    Applied {
        page: Some(page),
        touched,
    }
}

fn insert_page(nb: &mut Notebook, index: usize, page: &Page) -> usize {
    let at = index.min(nb.pages.len());
    nb.pages.insert(at, page.clone());
    at
}

fn remove_page(nb: &mut Notebook, index: usize) -> usize {
    if index < nb.pages.len() {
        nb.pages.remove(index);
    }
    after_removal(index, nb.pages.len())
}

fn set_page(nb: &mut Notebook, index: usize, page: &Page) {
    if let Some(p) = nb.pages.get_mut(index) {
        p.clone_from(page);
    }
}

fn rename_page(nb: &mut Notebook, index: usize, name: &str) {
    if let Some(p) = nb.pages.get_mut(index) {
        name.clone_into(&mut p.name);
    }
}

impl Edit {
    /// Applies the edit (forward).
    pub fn apply(&self, nb: &mut Notebook) -> Applied {
        match self {
            Self::Page { page, edit } => {
                let touched = nb
                    .pages
                    .get_mut(*page)
                    .map_or(Touched::Meta, |p| edit.apply(&mut p.drawing));
                page_applied(*page, touched)
            }
            Self::AddPage { index, page } => {
                page_applied(insert_page(nb, *index, page), Touched::Pages)
            }
            Self::DeletePage { index, .. } => page_applied(remove_page(nb, *index), Touched::Pages),
            Self::MovePage { from, to } => {
                move_item(&mut nb.pages, *from, *to);
                page_applied(*to, Touched::Pages)
            }
            Self::RenamePage { index, after, .. } => {
                rename_page(nb, *index, after);
                page_applied(*index, Touched::Meta)
            }
            Self::ReplacePage { index, after, .. } => {
                set_page(nb, *index, after);
                page_applied(*index, Touched::Pages)
            }
            Self::Replace { after, .. } => {
                nb.clone_from(after);
                Applied {
                    page: None,
                    touched: Touched::Pages,
                }
            }
        }
    }

    /// Reverts the edit (backward).
    pub fn revert(&self, nb: &mut Notebook) -> Applied {
        match self {
            Self::Page { page, edit } => {
                let touched = nb
                    .pages
                    .get_mut(*page)
                    .map_or(Touched::Meta, |p| edit.revert(&mut p.drawing));
                page_applied(*page, touched)
            }
            Self::AddPage { index, .. } => page_applied(remove_page(nb, *index), Touched::Pages),
            Self::DeletePage { index, page } => {
                page_applied(insert_page(nb, *index, page), Touched::Pages)
            }
            Self::MovePage { from, to } => {
                move_item(&mut nb.pages, *to, *from);
                page_applied(*from, Touched::Pages)
            }
            Self::RenamePage { index, before, .. } => {
                rename_page(nb, *index, before);
                page_applied(*index, Touched::Meta)
            }
            Self::ReplacePage { index, before, .. } => {
                set_page(nb, *index, before);
                page_applied(*index, Touched::Pages)
            }
            Self::Replace { before, .. } => {
                nb.clone_from(before);
                Applied {
                    page: None,
                    touched: Touched::Pages,
                }
            }
        }
    }

    /// An estimate of the bytes the edit holds.
    pub fn heap_bytes(&self) -> usize {
        size_of::<Self>()
            + match self {
                Self::Page { edit, .. } => edit.heap_bytes(),
                Self::AddPage { page, .. } | Self::DeletePage { page, .. } => {
                    size_of::<Page>() + page.heap_bytes()
                }
                Self::RenamePage { before, after, .. } => before.capacity() + after.capacity(),
                Self::ReplacePage { before, after, .. } => {
                    2 * size_of::<Page>() + before.heap_bytes() + after.heap_bytes()
                }
                Self::Replace { before, after } => {
                    2 * size_of::<Notebook>() + before.heap_bytes() + after.heap_bytes()
                }
                Self::MovePage { .. } => 0,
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

/// Merges `new` into `last` when both change the opacity of the same layer or group of the
/// same page; `true` when merged.
fn coalesce(last: &mut Edit, new: &Edit) -> bool {
    let (
        Edit::Page {
            page: last_page,
            edit: last_edit,
        },
        Edit::Page {
            page: new_page,
            edit: new_edit,
        },
    ) = (last, new)
    else {
        return false;
    };
    if *last_page != *new_page {
        return false;
    }
    match (last_edit, new_edit) {
        (
            PageEdit::LayerOpacity {
                index: a, after, ..
            },
            PageEdit::LayerOpacity {
                index: b,
                after: next,
                ..
            },
        ) if *a == *b => {
            *after = *next;
            true
        }
        (
            PageEdit::GroupOpacity { id: a, after, .. },
            PageEdit::GroupOpacity {
                id: b, after: next, ..
            },
        ) if *a == *b => {
            *after = *next;
            true
        }
        _ => false,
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

    /// Records an edit already applied to the notebook; clears the redo stack.
    pub fn push(&mut self, edit: Edit) {
        self.clear_redo();
        if let Some(last) = self.undo.back_mut()
            && coalesce(last, &edit)
        {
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
    pub fn undo(&mut self, nb: &mut Notebook) -> Option<Applied> {
        let edit = self.undo.pop_back()?;
        let applied = edit.revert(nb);
        self.redo.push(edit);
        Some(applied)
    }

    /// Re-applies the last undone edit; `None` when there is nothing to redo.
    pub fn redo(&mut self, nb: &mut Notebook) -> Option<Applied> {
        let edit = self.redo.pop()?;
        let applied = edit.apply(nb);
        self.undo.push_back(edit);
        Some(applied)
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
    use crate::model::{BrushKind, PageId, Rgb8, StrokePoint};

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

    fn page(page: usize, edit: PageEdit) -> Edit {
        Edit::Page { page, edit }
    }

    fn apply(h: &mut History, nb: &mut Notebook, e: Edit) -> Applied {
        let a = e.apply(nb);
        h.push(e);
        a
    }

    fn two_pages() -> Notebook {
        let mut nb = Notebook::new(10, 10);
        let p = nb.blank_page();
        nb.pages.push(p);
        nb
    }

    #[test]
    fn undo_redo_strokes_and_layers() {
        let mut nb = Notebook::new(10, 10);
        let mut h = History::default();
        let original = nb.clone();
        apply(
            &mut h,
            &mut nb,
            page(
                0,
                PageEdit::AddStrokes {
                    layer: 0,
                    strokes: vec![stroke(3), stroke(2)],
                },
            ),
        );
        apply(
            &mut h,
            &mut nb,
            page(
                0,
                PageEdit::AddLayer {
                    index: 1,
                    layer: Layer::new("Top"),
                },
            ),
        );
        apply(
            &mut h,
            &mut nb,
            page(0, PageEdit::MoveLayer { from: 1, to: 0 }),
        );
        apply(
            &mut h,
            &mut nb,
            page(
                0,
                PageEdit::RenameLayer {
                    index: 0,
                    before: "Top".into(),
                    after: "Sky".into(),
                },
            ),
        );
        apply(
            &mut h,
            &mut nb,
            page(
                0,
                PageEdit::LayerVisible {
                    index: 0,
                    visible: false,
                },
            ),
        );
        let edited = nb.clone();
        let d = &nb.pages[0].drawing;
        assert_eq!(d.layers[0].name, "Sky");
        assert!(!d.layers[0].visible);
        assert_eq!(d.layers[1].strokes.len(), 2);
        while h.undo(&mut nb).is_some() {}
        assert_eq!(nb, original);
        assert!(!h.can_undo());
        while h.redo(&mut nb).is_some() {}
        assert_eq!(nb, edited);
        // A new edit after an undo clears the redo stack.
        h.undo(&mut nb);
        let top = nb.pages[0].drawing.layers[1].clone();
        apply(
            &mut h,
            &mut nb,
            page(
                0,
                PageEdit::DeleteLayer {
                    index: 1,
                    layer: top,
                },
            ),
        );
        assert!(!h.can_redo());
        assert_eq!(nb.pages[0].drawing.layers.len(), 1);
        h.undo(&mut nb);
        assert_eq!(nb.pages[0].drawing.layers.len(), 2);
        assert_eq!(nb.pages[0].drawing.layers[1].strokes.len(), 2);
    }

    /// Every page edit variant: apply changes the drawing, revert gives it back, and the
    /// touched value is the documented one.
    #[test]
    fn every_page_edit_applies_and_reverts() {
        let mut d = Drawing::new(10, 10);
        d.layers.push(Layer::new("Top"));
        d.groups.push(Group::new(GroupId(1), "Sky", None));
        d.layers[1].group = Some(GroupId(1));
        let mut merged = d.layers[0].clone();
        merged.strokes.push(stroke(2));
        let edits = [
            (
                PageEdit::AddStrokes {
                    layer: 0,
                    strokes: vec![stroke(1)],
                },
                Touched::Layer(0),
            ),
            (
                PageEdit::AddLayer {
                    index: 1,
                    layer: Layer::new("Mid"),
                },
                Touched::Stack,
            ),
            (
                PageEdit::DeleteLayer {
                    index: 0,
                    layer: d.layers[0].clone(),
                },
                Touched::Stack,
            ),
            (PageEdit::MoveLayer { from: 0, to: 1 }, Touched::Stack),
            (
                PageEdit::RenameLayer {
                    index: 0,
                    before: "Layer 1".into(),
                    after: "Ground".into(),
                },
                Touched::Meta,
            ),
            (
                PageEdit::LayerOpacity {
                    index: 1,
                    before: 1.0,
                    after: 0.5,
                },
                Touched::Composite(1),
            ),
            (
                PageEdit::LayerVisible {
                    index: 0,
                    visible: false,
                },
                Touched::Composite(0),
            ),
            (
                PageEdit::LayerLocked {
                    index: 0,
                    locked: true,
                },
                Touched::Meta,
            ),
            (
                PageEdit::SetLayerGroup {
                    index: 0,
                    before: None,
                    after: Some(GroupId(1)),
                },
                Touched::Stack,
            ),
            (
                PageEdit::ReplaceLayer {
                    index: 0,
                    before: Box::new(d.layers[0].clone()),
                    after: Box::new(merged),
                },
                Touched::Stack,
            ),
            (
                PageEdit::AddGroup {
                    group: Group::new(GroupId(2), "Stars", Some(GroupId(1))),
                },
                Touched::Stack,
            ),
            (
                PageEdit::DeleteGroup {
                    group: d.groups[0].clone(),
                },
                Touched::Stack,
            ),
            (
                PageEdit::RenameGroup {
                    id: GroupId(1),
                    before: "Sky".into(),
                    after: "Night".into(),
                },
                Touched::Meta,
            ),
            (
                PageEdit::GroupOpacity {
                    id: GroupId(1),
                    before: 1.0,
                    after: 0.25,
                },
                Touched::Stack,
            ),
            (
                PageEdit::GroupVisible {
                    id: GroupId(1),
                    visible: false,
                },
                Touched::Stack,
            ),
            (
                PageEdit::SetGroupParent {
                    id: GroupId(1),
                    before: None,
                    after: Some(GroupId(1)),
                },
                Touched::Stack,
            ),
            (
                PageEdit::Batch(vec![
                    PageEdit::RenameLayer {
                        index: 0,
                        before: "Layer 1".into(),
                        after: "A".into(),
                    },
                    PageEdit::LayerLocked {
                        index: 1,
                        locked: true,
                    },
                ]),
                Touched::Meta,
            ),
            (
                PageEdit::Batch(vec![
                    PageEdit::AddLayer {
                        index: 2,
                        layer: Layer::new("New"),
                    },
                    PageEdit::MoveLayer { from: 2, to: 0 },
                    PageEdit::RenameLayer {
                        index: 0,
                        before: "New".into(),
                        after: "Newer".into(),
                    },
                    PageEdit::SetLayerGroup {
                        index: 0,
                        before: None,
                        after: Some(GroupId(1)),
                    },
                ]),
                Touched::Stack,
            ),
        ];
        for (edit, touched) in edits {
            let mut x = d.clone();
            assert_eq!(edit.apply(&mut x), touched, "{edit:?}");
            assert_ne!(x, d, "{edit:?} changed nothing");
            assert_eq!(edit.revert(&mut x), touched, "{edit:?}");
            assert_eq!(x, d, "{edit:?} did not revert");
            assert!(edit.heap_bytes() >= size_of::<PageEdit>());
        }
    }

    #[test]
    fn groups_stay_sorted_by_id() {
        let mut d = Drawing::new(10, 10);
        for id in [3, 1, 2] {
            PageEdit::AddGroup {
                group: Group::new(GroupId(id), "G", None),
            }
            .apply(&mut d);
        }
        let ids: Vec<u32> = d.groups.iter().map(|g| g.id.0).collect();
        assert_eq!(ids, [1, 2, 3]);
    }

    #[test]
    fn page_edits_apply_revert_and_say_which_page_to_show() {
        let nb = two_pages();
        let mut renamed = nb.pages[1].clone();
        renamed.name = "Cover".into();
        renamed.drawing.layers[0].strokes.push(stroke(2));
        let mut other = Notebook::new(10, 10);
        other.pages[0].name = "Other".into();
        let cases: Vec<(Edit, Option<usize>, Option<usize>)> = vec![
            (
                page(
                    1,
                    PageEdit::AddStrokes {
                        layer: 0,
                        strokes: vec![stroke(1)],
                    },
                ),
                Some(1),
                Some(1),
            ),
            (
                Edit::AddPage {
                    index: 2,
                    page: Box::new(nb.blank_page()),
                },
                Some(2),
                Some(1),
            ),
            (
                Edit::AddPage {
                    index: 0,
                    page: Box::new(nb.blank_page()),
                },
                Some(0),
                Some(0),
            ),
            (
                Edit::DeletePage {
                    index: 1,
                    page: Box::new(nb.pages[1].clone()),
                },
                Some(0),
                Some(1),
            ),
            (Edit::MovePage { from: 0, to: 1 }, Some(1), Some(0)),
            (
                Edit::RenamePage {
                    index: 0,
                    before: "Page 1".into(),
                    after: "Cover".into(),
                },
                Some(0),
                Some(0),
            ),
            (
                Edit::ReplacePage {
                    index: 1,
                    before: Box::new(nb.pages[1].clone()),
                    after: Box::new(renamed),
                },
                Some(1),
                Some(1),
            ),
            (
                Edit::Replace {
                    before: Box::new(nb.clone()),
                    after: Box::new(other),
                },
                None,
                None,
            ),
        ];
        for (edit, on_apply, on_revert) in cases {
            let mut x = nb.clone();
            let a = edit.apply(&mut x);
            assert_eq!(a.page, on_apply, "{edit:?}");
            assert_ne!(x, nb, "{edit:?} changed nothing");
            let r = edit.revert(&mut x);
            assert_eq!(r.page, on_revert, "{edit:?}");
            assert_eq!(x, nb, "{edit:?} did not revert");
            let pages_touched = !matches!(edit, Edit::Page { .. } | Edit::RenamePage { .. });
            assert_eq!(a.touched == Touched::Pages, pages_touched, "{edit:?}");
        }
    }

    #[test]
    fn undoing_a_stroke_on_another_page_reports_that_page() {
        let mut nb = two_pages();
        let mut h = History::default();
        apply(
            &mut h,
            &mut nb,
            page(
                1,
                PageEdit::AddStrokes {
                    layer: 0,
                    strokes: vec![stroke(2)],
                },
            ),
        );
        apply(
            &mut h,
            &mut nb,
            Edit::RenamePage {
                index: 0,
                before: "Page 1".into(),
                after: "Cover".into(),
            },
        );
        assert_eq!(h.undo(&mut nb).map(|a| a.page), Some(Some(0)));
        let a = h.undo(&mut nb).unwrap();
        assert_eq!(a.page, Some(1));
        assert_eq!(a.touched, Touched::Layer(0));
        assert_eq!(nb.pages[1].drawing.stroke_count(), 0);
        assert_eq!(nb.pages[1].id, PageId(2));
    }

    #[test]
    fn opacity_drags_merge_into_one_step_per_page_and_target() {
        let mut nb = two_pages();
        let mut h = History::default();
        for (before, after) in [(1.0, 0.9), (0.9, 0.7), (0.7, 0.4)] {
            apply(
                &mut h,
                &mut nb,
                page(
                    0,
                    PageEdit::LayerOpacity {
                        index: 0,
                        before,
                        after,
                    },
                ),
            );
        }
        assert_eq!(h.undo_len(), 1);
        assert_eq!(nb.pages[0].drawing.layers[0].opacity, 0.4);
        // The same layer index on another page is another step.
        apply(
            &mut h,
            &mut nb,
            page(
                1,
                PageEdit::LayerOpacity {
                    index: 0,
                    before: 1.0,
                    after: 0.5,
                },
            ),
        );
        assert_eq!(h.undo_len(), 2);
        // Group opacity merges per group.
        nb.pages[0]
            .drawing
            .groups
            .push(Group::new(GroupId(1), "G", None));
        nb.pages[0]
            .drawing
            .groups
            .push(Group::new(GroupId(2), "H", None));
        for (id, before, after) in [(1, 1.0, 0.8), (1, 0.8, 0.6), (2, 1.0, 0.5), (2, 0.5, 0.3)] {
            apply(
                &mut h,
                &mut nb,
                page(
                    0,
                    PageEdit::GroupOpacity {
                        id: GroupId(id),
                        before,
                        after,
                    },
                ),
            );
        }
        assert_eq!(h.undo_len(), 4);
        h.undo(&mut nb);
        assert_eq!(nb.pages[0].drawing.groups[1].opacity, 1.0);
        assert_eq!(nb.pages[0].drawing.groups[0].opacity, 0.6);
        h.undo(&mut nb);
        h.undo(&mut nb);
        h.undo(&mut nb);
        assert_eq!(nb.pages[0].drawing.layers[0].opacity, 1.0);
    }

    #[test]
    fn the_budget_forgets_the_oldest_edits() {
        let mut nb = Notebook::new(10, 10);
        let add = || {
            page(
                0,
                PageEdit::AddStrokes {
                    layer: 0,
                    strokes: vec![stroke(100)],
                },
            )
        };
        let one = add().heap_bytes();
        let mut h = History::with_budget(one * 10);
        for _ in 0..25 {
            apply(&mut h, &mut nb, add());
        }
        assert!(h.bytes() <= one * 10);
        assert_eq!(h.undo_len(), 10);
        assert_eq!(h.dropped(), 15);
        while h.undo(&mut nb).is_some() {}
        // The forgotten strokes stay in the drawing.
        assert_eq!(nb.pages[0].drawing.layers[0].strokes.len(), 15);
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
