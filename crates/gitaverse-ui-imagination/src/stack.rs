//! The layer stack's planners: grouping, ungrouping, moving, duplicating, merging and
//! flattening, as pure functions.
//!
//! Each planner reads a page's [`Drawing`] and returns the [`PageEdit`] that does the
//! operation (the editor applies and records it), or why it is refused. Every edit keeps the
//! group invariant of [`crate::model`]: each group's leaf layers form one non-empty contiguous
//! range, and groups nest at most [`MAX_GROUP_DEPTH`] deep. An edit made of several steps is a
//! [`PageEdit::Batch`]; a single step is returned as itself.
//!
//! Merging and flattening bake a layer's (and inner groups') opacity into its strokes'
//! opacity (a merged layer takes the higher of the two opacities, so no stroke is clamped).
//! That is exact where strokes do not overlap each other (within a layer or across the
//! merged layers), or when the opacities are all 1; where translucent strokes overlap, the
//! result differs a little from before, as in other vector editors that merge without
//! rasterizing.

use crate::export::has_eraser;
use crate::history::{PageEdit, move_item};
use crate::model::{Drawing, Group, GroupId, Layer, MAX_GROUP_DEPTH, UNIT_DECIMALS, quantize};

/// An item of the layer stack: a layer (by index) or a group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum StackItem {
    /// The layer at this index.
    Layer(usize),
    /// A group.
    Group(GroupId),
}

/// A row of the layers panel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StackRow {
    /// A group's header row.
    Group {
        /// The group.
        id: GroupId,
        /// Its nesting (0 = top level).
        depth: usize,
        /// Whether its contents are hidden in the panel.
        collapsed: bool,
    },
    /// A layer row.
    Layer {
        /// The layer's index.
        index: usize,
        /// Its nesting (0 = top level).
        depth: usize,
    },
}

/// Why layers cannot be grouped.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum GroupRefused {
    /// Nothing selected.
    #[error("Select layers or groups to group")]
    Empty,
    /// The items are not in the same group.
    #[error("Select layers in the same group")]
    NotSiblings,
    /// The new group would nest too deep.
    #[error("Groups can be nested 4 deep at most")]
    TooDeep,
}

/// Why layers cannot be merged or a group flattened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum MergeRefused {
    /// The layer is the bottom of its group.
    #[error("There is no layer below in the same group")]
    NoLayerBelow,
    /// One of the layers is hidden.
    #[error("Show the layers to merge them")]
    Hidden,
    /// The upper layer erases.
    #[error("The layer above has eraser strokes, which would erase the layer below")]
    Eraser,
    /// One of the layers is locked.
    #[error("The layer is locked")]
    Locked,
    /// The lower layer's opacity is 0.
    #[error("The layer below is fully transparent")]
    ZeroOpacity,
    /// A group with nothing visible to flatten.
    #[error("The group has no visible layer")]
    NothingVisible,
}

/// An edit being built: each step is applied to a scratch copy of the layer stack (without
/// strokes) as it is added, so later steps see the indices earlier ones produced.
struct Plan<'a> {
    original: &'a Drawing,
    scratch: Drawing,
    /// For each scratch layer, its index in `original` (`None`: added by the plan).
    origin: Vec<Option<usize>>,
    edits: Vec<PageEdit>,
}

impl<'a> Plan<'a> {
    fn new(original: &'a Drawing) -> Self {
        let mut scratch = original.clone();
        for l in &mut scratch.layers {
            l.strokes = Vec::new();
        }
        Self {
            original,
            origin: (0..original.layers.len()).map(Some).collect(),
            scratch,
            edits: Vec::new(),
        }
    }

    fn push(&mut self, edit: PageEdit) {
        match &edit {
            PageEdit::AddLayer { index, .. } => {
                let at = (*index).min(self.origin.len());
                self.origin.insert(at, None);
            }
            PageEdit::DeleteLayer { index, .. } => {
                if *index < self.origin.len() {
                    self.origin.remove(*index);
                }
            }
            PageEdit::MoveLayer { from, to } => move_item(&mut self.origin, *from, *to),
            _ => {}
        }
        let mut light = edit.clone();
        if let PageEdit::AddLayer { layer, .. } = &mut light {
            layer.strokes = Vec::new();
        }
        light.apply(&mut self.scratch);
        self.edits.push(edit);
    }

    /// The layer at scratch index `k` as the real drawing has it at this point of the plan.
    fn real_layer(&self, k: usize) -> Option<Layer> {
        let meta = self.scratch.layers.get(k)?;
        // Planners never delete a layer they added, so a layer without an origin is empty.
        let strokes = match self.origin.get(k).copied().flatten() {
            Some(o) => self.original.layers.get(o)?.strokes.clone(),
            None => Vec::new(),
        };
        Some(Layer {
            strokes,
            ..meta.clone()
        })
    }

    fn delete_layer(&mut self, k: usize) {
        if let Some(layer) = self.real_layer(k) {
            self.push(PageEdit::DeleteLayer { index: k, layer });
        }
    }

    fn delete_group(&mut self, id: GroupId) {
        if let Some(group) = self.scratch.group(id).cloned() {
            self.push(PageEdit::DeleteGroup { group });
        }
    }

    fn set_layer_group(&mut self, index: usize, after: Option<GroupId>) {
        if let Some(before) = self.scratch.layers.get(index).map(|l| l.group)
            && before != after
        {
            self.push(PageEdit::SetLayerGroup {
                index,
                before,
                after,
            });
        }
    }

    fn set_group_parent(&mut self, id: GroupId, after: Option<GroupId>) {
        if let Some(before) = self.scratch.group(id).map(|g| g.parent)
            && before != after
        {
            self.push(PageEdit::SetGroupParent { id, before, after });
        }
    }

    fn move_layer(&mut self, from: usize, to: usize) {
        if from != to {
            self.push(PageEdit::MoveLayer { from, to });
        }
    }

    /// Deletes the groups the plan left without layers.
    fn drop_emptied(&mut self) {
        loop {
            let empty = self
                .scratch
                .groups
                .iter()
                .map(|g| g.id)
                .find(|&id| self.scratch.group_range(id).is_none());
            match empty {
                Some(id) => self.delete_group(id),
                None => break,
            }
        }
    }

    fn finish(mut self) -> Option<PageEdit> {
        match self.edits.len() {
            0 => None,
            1 => self.edits.pop(),
            _ => Some(PageEdit::Batch(self.edits)),
        }
    }
}

/// Whether `item` exists on the page.
fn exists(d: &Drawing, item: StackItem) -> bool {
    match item {
        StackItem::Layer(i) => i < d.layers.len(),
        StackItem::Group(id) => d.group(id).is_some(),
    }
}

/// The direct parent of `item` (`None`: the top level, or the item does not exist).
fn parent_of(d: &Drawing, item: StackItem) -> Option<GroupId> {
    match item {
        StackItem::Layer(i) => d.layers.get(i).and_then(|l| l.group),
        StackItem::Group(id) => d.group(id).and_then(|g| g.parent),
    }
}

/// The leaf range of `item`.
fn item_range(d: &Drawing, item: StackItem) -> Option<std::ops::Range<usize>> {
    match item {
        StackItem::Layer(i) => (i < d.layers.len()).then_some(i..i + 1),
        StackItem::Group(id) => d.group_range(id),
    }
}

/// How many levels a group's subtree spans (1 for a group without inner groups).
fn subtree_depth(d: &Drawing, id: GroupId) -> usize {
    let base = d.depth_of_group(id);
    d.descendants(id)
        .into_iter()
        .map(|g| d.depth_of_group(g).saturating_sub(base) + 1)
        .max()
        .unwrap_or(1)
}

/// The range of `parent` (the whole stack for the top level).
fn parent_range(d: &Drawing, parent: Option<GroupId>) -> Option<std::ops::Range<usize>> {
    match parent {
        Some(p) => d.group_range(p),
        None => Some(0..d.layers.len()),
    }
}

/// The child of `parent` whose block holds layer `index`.
fn child_at(d: &Drawing, parent: Option<GroupId>, index: usize) -> Option<StackItem> {
    let layer = d.layers.get(index)?;
    if layer.group == parent {
        return Some(StackItem::Layer(index));
    }
    let chain = d.ancestors(layer.group);
    let at = match parent {
        Some(p) => chain.iter().position(|&g| g == p)?,
        None => chain.len(),
    };
    let child = chain.get(at.checked_sub(1)?)?;
    Some(StackItem::Group(*child))
}

/// Whether `items` can be grouped ([`group_items`] without building the edit; cheap enough
/// for every frame).
///
/// # Errors
///
/// The [`GroupRefused`] reason.
pub fn can_group(d: &Drawing, items: &[StackItem]) -> Result<(), GroupRefused> {
    groupable(d, items).map(|_| ())
}

/// The existing `items`, sorted, and their common parent.
fn groupable(
    d: &Drawing,
    items: &[StackItem],
) -> Result<(Vec<StackItem>, Option<GroupId>), GroupRefused> {
    let mut items: Vec<StackItem> = items.iter().copied().filter(|&it| exists(d, it)).collect();
    items.sort();
    items.dedup();
    let Some(&first) = items.first() else {
        return Err(GroupRefused::Empty);
    };
    let parent = parent_of(d, first);
    if items.iter().any(|&it| parent_of(d, it) != parent) {
        return Err(GroupRefused::NotSiblings);
    }
    let parent_depth = parent.map_or(0, |p| d.depth_of_group(p));
    let inner = items
        .iter()
        .map(|&it| match it {
            StackItem::Layer(_) => 0,
            StackItem::Group(id) => subtree_depth(d, id),
        })
        .max()
        .unwrap_or(0);
    if parent_depth + 1 + inner > MAX_GROUP_DEPTH {
        return Err(GroupRefused::TooDeep);
    }
    Ok((items, parent))
}

/// Groups `items` (siblings: layers and groups with the same parent) into a new group, which
/// takes their place at the topmost item's position. Returns the edit and the new group's id.
///
/// # Errors
///
/// [`GroupRefused`] when nothing is selected, the items are not siblings, or the new group
/// would nest deeper than [`MAX_GROUP_DEPTH`].
pub fn group_items(d: &Drawing, items: &[StackItem]) -> Result<(PageEdit, GroupId), GroupRefused> {
    let (items, parent) = groupable(d, items)?;
    let group = Group::new(d.next_group_id(), d.next_group_name(), parent);
    let id = group.id;
    let mut leaves: Vec<usize> = items
        .iter()
        .filter_map(|&it| item_range(d, it))
        .flatten()
        .collect();
    leaves.sort_unstable();
    leaves.dedup();
    let mut plan = Plan::new(d);
    plan.push(PageEdit::AddGroup { group });
    for &it in &items {
        match it {
            StackItem::Layer(i) => plan.set_layer_group(i, Some(id)),
            StackItem::Group(g) => plan.set_group_parent(g, Some(id)),
        }
    }
    // Gather the leaves into one block under the topmost: from the top down, each one moves
    // directly under the block built so far (lower leaves keep their indices meanwhile).
    if let Some(&anchor) = leaves.last() {
        let mut top = anchor;
        for &leaf in leaves.iter().rev() {
            plan.move_layer(leaf, top);
            top = top.saturating_sub(1);
        }
    }
    plan.finish()
        .map(|edit| (edit, id))
        .ok_or(GroupRefused::Empty)
}

/// Separates group `id`: its children move to its parent, in place, and the group goes.
pub fn ungroup(d: &Drawing, id: GroupId) -> Option<PageEdit> {
    let group = d.group(id)?;
    let parent = group.parent;
    let mut plan = Plan::new(d);
    for i in 0..d.layers.len() {
        if d.layers[i].group == Some(id) {
            plan.set_layer_group(i, parent);
        }
    }
    for g in d.groups.iter().filter(|g| g.parent == Some(id)) {
        plan.set_group_parent(g.id, parent);
    }
    plan.delete_group(id);
    plan.drop_emptied();
    plan.finish()
}

/// Deletes group `id` with its layers and inner groups (and the groups that leaves empty);
/// `None` when that would leave the page without a layer.
pub fn delete_group(d: &Drawing, id: GroupId) -> Option<PageEdit> {
    let range = d.group_range(id)?;
    if range.len() >= d.layers.len() {
        return None;
    }
    let mut plan = Plan::new(d);
    for k in range.rev() {
        plan.delete_layer(k);
    }
    plan.drop_emptied();
    plan.finish()
}

/// Deletes layer `index` and the groups that leaves empty; `None` for the page's last layer
/// or a bad index.
pub fn delete_layer(d: &Drawing, index: usize) -> Option<PageEdit> {
    if index >= d.layers.len() || d.layers.len() <= 1 {
        return None;
    }
    let mut plan = Plan::new(d);
    plan.delete_layer(index);
    plan.drop_emptied();
    plan.finish()
}

/// Where the layer at `index` is after `edit` (`None`: the edit deletes it). Follows the
/// layer through the inserts, deletes and moves of a [`PageEdit::Batch`].
pub fn track_index(edit: &PageEdit, index: usize) -> Option<usize> {
    match edit {
        PageEdit::AddLayer { index: at, .. } => Some(if *at <= index { index + 1 } else { index }),
        PageEdit::DeleteLayer { index: at, .. } => match (*at).cmp(&index) {
            std::cmp::Ordering::Less => Some(index - 1),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some(index),
        },
        PageEdit::MoveLayer { from, to } => Some(if *from == index {
            *to
        } else if *from < index && *to >= index {
            index - 1
        } else if *from > index && *to <= index {
            index + 1
        } else {
            index
        }),
        PageEdit::Batch(edits) => edits.iter().try_fold(index, |i, e| track_index(e, i)),
        _ => Some(index),
    }
}

/// Duplicates layer `index` (unlocked, named `<name> copy`) just above it, in the same group.
/// Returns the edit and the copy's index.
pub fn duplicate_layer(d: &Drawing, index: usize) -> Option<(PageEdit, usize)> {
    let mut layer = d.layers.get(index)?.clone();
    layer.name = d.copy_layer_name(&layer.name);
    layer.locked = false;
    Some((
        PageEdit::AddLayer {
            index: index + 1,
            layer,
        },
        index + 1,
    ))
}

/// Duplicates group `id` with its layers and inner groups (new ids, `<name> copy`) just above
/// it, in the same parent. Returns the edit and the copy's id.
pub fn duplicate_group(d: &Drawing, id: GroupId) -> Option<(PageEdit, GroupId)> {
    let group = d.group(id)?;
    let range = d.group_range(id)?;
    let mut subtree = vec![id];
    let mut inner = d.descendants(id);
    inner.sort();
    subtree.extend(inner);
    let map: std::collections::BTreeMap<GroupId, GroupId> = subtree
        .iter()
        .zip(d.next_group_id().0..)
        .map(|(&g, n)| (g, GroupId(n)))
        .collect();
    let remap = |g: Option<GroupId>| g.map(|g| map.get(&g).copied().unwrap_or(g));
    let mut plan = Plan::new(d);
    for &g in &subtree {
        let Some(src) = d.group(g) else { continue };
        let mut copy = src.clone();
        copy.id = map.get(&g).copied().unwrap_or(g);
        if g == id {
            copy.name = format!("{} copy", group.name);
            copy.parent = group.parent;
        } else {
            copy.parent = remap(src.parent);
        }
        plan.push(PageEdit::AddGroup { group: copy });
    }
    let end = range.end;
    for (k, i) in range.enumerate() {
        let mut layer = d.layers[i].clone();
        layer.group = remap(layer.group);
        plan.push(PageEdit::AddLayer {
            index: end + k,
            layer,
        });
    }
    let copy_id = map.get(&id).copied()?;
    plan.finish().map(|e| (e, copy_id))
}

/// Moves layer `index` one step up within the group tree: out of the top of its group, past
/// the sibling layer above, or into the bottom of the sibling group above. Returns the edit
/// and the layer's new index.
pub fn move_layer_up(d: &Drawing, index: usize) -> Option<(PageEdit, usize)> {
    step_layer(d, index, true)
}

/// [`move_layer_up`]'s mirror image.
pub fn move_layer_down(d: &Drawing, index: usize) -> Option<(PageEdit, usize)> {
    step_layer(d, index, false)
}

fn step_layer(d: &Drawing, index: usize, up: bool) -> Option<(PageEdit, usize)> {
    let layer = d.layers.get(index)?;
    let g = layer.group;
    let mut plan = Plan::new(d);
    // (a) At the edge of its group: it leaves the group (one level per press).
    if let Some(gid) = g
        && let Some(range) = d.group_range(gid)
        && (if up {
            index + 1 == range.end
        } else {
            index == range.start
        })
    {
        let parent = d.group(gid).and_then(|x| x.parent);
        plan.set_layer_group(index, parent);
        plan.drop_emptied();
        return plan.finish().map(|e| (e, index));
    }
    let neighbour = if up { index + 1 } else { index.checked_sub(1)? };
    let next = d.layers.get(neighbour)?;
    // (b) A sibling layer: swap.
    if next.group == g {
        plan.move_layer(index, neighbour);
        return plan.finish().map(|e| (e, neighbour));
    }
    // (c) A sibling group: enter it at its near end.
    if let Some(StackItem::Group(s)) = child_at(d, g, neighbour) {
        plan.set_layer_group(index, Some(s));
        return plan.finish().map(|e| (e, index));
    }
    None
}

/// Moves group `id` one step up: past the sibling above (a layer or a whole group), or out of
/// the top of its parent.
pub fn move_group_up(d: &Drawing, id: GroupId) -> Option<PageEdit> {
    step_group(d, id, true)
}

/// [`move_group_up`]'s mirror image.
pub fn move_group_down(d: &Drawing, id: GroupId) -> Option<PageEdit> {
    step_group(d, id, false)
}

fn step_group(d: &Drawing, id: GroupId, up: bool) -> Option<PageEdit> {
    let parent = d.group(id)?.parent;
    let r = d.group_range(id)?;
    let pr = parent_range(d, parent)?;
    let mut plan = Plan::new(d);
    let at_edge = if up {
        r.end >= pr.end
    } else {
        r.start <= pr.start
    };
    if at_edge {
        let p = parent?;
        let grand = d.group(p).and_then(|x| x.parent);
        plan.set_group_parent(id, grand);
        plan.drop_emptied();
        return plan.finish();
    }
    let neighbour = if up { r.end } else { r.start.checked_sub(1)? };
    let other = item_range(d, child_at(d, parent, neighbour)?)?;
    if up {
        // The block above moves under this group, bottom leaf first.
        for k in 0..other.len() {
            plan.move_layer(r.end + k, r.start + k);
        }
    } else {
        // The block below moves over this group, top leaf first.
        for k in 0..other.len() {
            plan.move_layer(r.start - 1 - k, r.end - 1 - k);
        }
    }
    plan.finish()
}

/// Moves `item` out of its group into the group's parent, just above the group (deleting the
/// groups that leaves empty). Returns the edit and, for a layer, its new index.
pub fn move_out_of_group(d: &Drawing, item: StackItem) -> Option<(PageEdit, Option<usize>)> {
    if !exists(d, item) {
        return None;
    }
    let old = parent_of(d, item)?;
    let grand = d.group(old)?.parent;
    let block = item_range(d, item)?;
    let outer = d.group_range(old)?;
    let mut plan = Plan::new(d);
    match item {
        StackItem::Layer(i) => plan.set_layer_group(i, grand),
        StackItem::Group(g) => plan.set_group_parent(g, grand),
    }
    for k in 0..block.len() {
        plan.move_layer(block.end - 1 - k, outer.end - 1 - k);
    }
    plan.drop_emptied();
    let new_index = match item {
        StackItem::Layer(_) => Some(outer.end - 1),
        StackItem::Group(_) => None,
    };
    plan.finish().map(|e| (e, new_index))
}

/// Moves layer `index` into group `id`, at its top (dropping the layer on the group's row).
/// Returns the edit and the layer's new index; `None` for a locked layer or a bad index.
pub fn move_into_group(d: &Drawing, index: usize, id: GroupId) -> Option<(PageEdit, usize)> {
    let layer = d.layers.get(index)?;
    if layer.locked || layer.group == Some(id) && d.group_range(id)?.end == index + 1 {
        return None;
    }
    let range = d.group_range(id)?;
    let to = if index < range.start || range.contains(&index) {
        range.end - 1
    } else {
        range.end
    };
    let mut plan = Plan::new(d);
    plan.set_layer_group(index, Some(id));
    plan.move_layer(index, to);
    plan.drop_emptied();
    plan.finish().map(|e| (e, to))
}

/// Whether layer `index` can be merged into the layer below it.
///
/// # Errors
///
/// The [`MergeRefused`] reason.
pub fn can_merge_down(d: &Drawing, index: usize) -> Result<(), MergeRefused> {
    let below = index.checked_sub(1).ok_or(MergeRefused::NoLayerBelow)?;
    let (Some(upper), Some(lower)) = (d.layers.get(index), d.layers.get(below)) else {
        return Err(MergeRefused::NoLayerBelow);
    };
    if upper.group != lower.group {
        return Err(MergeRefused::NoLayerBelow);
    }
    if !upper.visible || !lower.visible {
        return Err(MergeRefused::Hidden);
    }
    if upper.locked || lower.locked {
        return Err(MergeRefused::Locked);
    }
    if has_eraser(upper) {
        return Err(MergeRefused::Eraser);
    }
    if lower.opacity <= 0.0 {
        return Err(MergeRefused::ZeroOpacity);
    }
    Ok(())
}

/// Merges layer `index` into the layer below: the lower layer keeps its name, group and
/// visibility, takes the higher of the two layers' opacities and gets the upper layer's
/// strokes after its own. Each layer's strokes have their opacity scaled by that layer's
/// opacity over the merged one, so no stroke needs an opacity above 1 (see the module docs
/// on exactness).
///
/// # Errors
///
/// The [`MergeRefused`] reason ([`can_merge_down`]).
pub fn merge_down(d: &Drawing, index: usize) -> Result<PageEdit, MergeRefused> {
    can_merge_down(d, index)?;
    let below = index - 1;
    let (Some(upper), Some(lower)) = (d.layers.get(index), d.layers.get(below)) else {
        return Err(MergeRefused::NoLayerBelow);
    };
    // The merged layer takes the more opaque of the two opacities, so neither layer's
    // strokes need an opacity above 1 (which would be clamped and fade them).
    let opacity = lower.opacity.max(upper.opacity);
    let scale = |s: &crate::model::Stroke, factor: f32| {
        let mut s = s.clone();
        s.opacity = quantize((s.opacity * factor).min(1.0), UNIT_DECIMALS);
        s.quantize();
        s
    };
    let mut after = lower.clone();
    if opacity > lower.opacity {
        let factor = lower.opacity / opacity;
        after.strokes = lower.strokes.iter().map(|s| scale(s, factor)).collect();
        after.opacity = opacity;
    }
    let factor = upper.opacity / opacity;
    after
        .strokes
        .extend(upper.strokes.iter().map(|s| scale(s, factor)));
    Ok(PageEdit::Batch(vec![
        PageEdit::ReplaceLayer {
            index: below,
            before: Box::new(lower.clone()),
            after: Box::new(after),
        },
        PageEdit::DeleteLayer {
            index,
            layer: upper.clone(),
        },
    ]))
}

/// The leaves of group `id` that show when the group itself is shown: visible, with every
/// group strictly inside `id` on their way up visible too; with the product of those groups'
/// opacities.
fn visible_leaves(d: &Drawing, id: GroupId) -> Vec<(usize, f32)> {
    let Some(range) = d.group_range(id) else {
        return Vec::new();
    };
    range
        .filter_map(|i| {
            let layer = &d.layers[i];
            if !layer.visible {
                return None;
            }
            let mut opacity = 1.0;
            for g in d.ancestors(layer.group) {
                if g == id {
                    break;
                }
                let group = d.group(g)?;
                if !group.visible {
                    return None;
                }
                opacity *= group.opacity;
            }
            Some((i, opacity))
        })
        .collect()
}

/// Whether group `id` can be flattened; the number of hidden layers flattening discards.
///
/// # Errors
///
/// The [`MergeRefused`] reason.
pub fn can_flatten_group(d: &Drawing, id: GroupId) -> Result<usize, MergeRefused> {
    let range = d.group_range(id).ok_or(MergeRefused::NothingVisible)?;
    let shown = visible_leaves(d, id);
    if shown.is_empty() {
        return Err(MergeRefused::NothingVisible);
    }
    if shown.iter().any(|&(i, _)| d.layers[i].locked) {
        return Err(MergeRefused::Locked);
    }
    if shown.iter().skip(1).any(|&(i, _)| has_eraser(&d.layers[i])) {
        return Err(MergeRefused::Eraser);
    }
    Ok(range.len() - shown.len())
}

/// Flattens group `id` into one layer named after it, in its place, with the group's
/// visibility and opacity: the visible layers' strokes bottom up, each stroke's opacity times
/// its layer's and its inner groups' (hidden layers are discarded). Returns the edit and the
/// new layer's index.
///
/// # Errors
///
/// The [`MergeRefused`] reason ([`can_flatten_group`]).
pub fn flatten_group(d: &Drawing, id: GroupId) -> Result<(PageEdit, usize), MergeRefused> {
    can_flatten_group(d, id)?;
    let group = d.group(id).ok_or(MergeRefused::NothingVisible)?;
    let range = d.group_range(id).ok_or(MergeRefused::NothingVisible)?;
    let mut layer = Layer::new(group.name.clone());
    layer.group = group.parent;
    layer.visible = group.visible;
    layer.opacity = group.opacity;
    for (i, inner) in visible_leaves(d, id) {
        let source = &d.layers[i];
        let factor = source.opacity * inner;
        layer.strokes.extend(source.strokes.iter().map(|s| {
            let mut s = s.clone();
            s.opacity = quantize((s.opacity * factor).min(1.0), UNIT_DECIMALS);
            s.quantize();
            s
        }));
    }
    let start = range.start;
    let mut subtree = d.descendants(id);
    subtree.push(id);
    let mut plan = Plan::new(d);
    for k in range.rev() {
        plan.delete_layer(k);
    }
    // The group's subtree only: its parent gets the flattened layer back right after.
    for g in subtree {
        plan.delete_group(g);
    }
    plan.push(PageEdit::AddLayer {
        index: start,
        layer,
    });
    let edit = plan.finish().ok_or(MergeRefused::NothingVisible)?;
    Ok((edit, start))
}

#[cfg(test)]
#[allow(clippy::float_cmp, clippy::assert_is_empty, reason = "test data")]
mod tests;
