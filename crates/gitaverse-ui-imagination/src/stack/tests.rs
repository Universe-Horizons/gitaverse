use super::*;
use crate::model::{BrushKind, Rgb8, Stroke, StrokePoint};

/// A page from `layers` (bottom first: name and group number) and `groups` (number, parent).
fn page(layers: &[(&str, Option<u32>)], groups: &[(u32, Option<u32>)]) -> Drawing {
    let mut d = Drawing::new(100, 100);
    d.layers = layers
        .iter()
        .map(|&(name, g)| {
            let mut l = Layer::new(name);
            l.group = g.map(GroupId);
            l
        })
        .collect();
    d.groups = groups
        .iter()
        .map(|&(id, parent)| Group::new(GroupId(id), format!("G{id}"), parent.map(GroupId)))
        .collect();
    let mut check = d.clone();
    check.normalize_groups();
    assert_eq!(check, d, "the fixture breaks the invariant");
    d
}

/// The stack bottom first: name and group number.
fn stack(d: &Drawing) -> Vec<(String, Option<u32>)> {
    d.layers
        .iter()
        .map(|l| (l.name.clone(), l.group.map(|g| g.0)))
        .collect()
}

fn parents(d: &Drawing) -> Vec<(u32, Option<u32>)> {
    d.groups
        .iter()
        .map(|g| (g.id.0, g.parent.map(|p| p.0)))
        .collect()
}

fn s(name: &str, g: Option<u32>) -> (String, Option<u32>) {
    (name.to_owned(), g)
}

/// Applies `edit`, checks the invariant holds (normalizing changes nothing, depth within the
/// limit), reverts and checks the original comes back. Returns the edited page.
fn check(d: &Drawing, edit: &PageEdit) -> Drawing {
    let mut after = d.clone();
    edit.apply(&mut after);
    let mut normalized = after.clone();
    normalized.normalize_groups();
    assert_eq!(normalized, after, "the edit broke the group invariant");
    for g in &after.groups {
        assert!(after.depth_of_group(g.id) <= MAX_GROUP_DEPTH);
    }
    let mut back = after.clone();
    edit.revert(&mut back);
    assert_eq!(&back, d, "revert did not give the original back");
    after
}

fn line(opacity: f32) -> Stroke {
    let mut s = Stroke {
        brush: BrushKind::Ink,
        color: Rgb8::BLACK,
        size: 4.0,
        opacity,
        points: vec![
            StrokePoint::new(1.0, 1.0, 1.0),
            StrokePoint::new(9.0, 9.0, 1.0),
        ],
        fill: None,
        dynamics: None,
    };
    s.quantize();
    s
}

fn eraser() -> Stroke {
    Stroke {
        brush: BrushKind::Eraser,
        ..line(1.0)
    }
}

#[test]
fn grouping_siblings_gathers_them_under_the_topmost() {
    let d = page(&[("A", None), ("B", None), ("C", None), ("D", None)], &[]);
    let (edit, id) = group_items(&d, &[StackItem::Layer(0), StackItem::Layer(2)]).unwrap();
    assert_eq!(id, GroupId(1));
    let after = check(&d, &edit);
    assert_eq!(
        stack(&after),
        [s("B", None), s("A", Some(1)), s("C", Some(1)), s("D", None)]
    );
    assert_eq!(after.groups[0].name, "Group 1");
    // Grouping that group with D nests it.
    let (edit, id) =
        group_items(&after, &[StackItem::Group(GroupId(1)), StackItem::Layer(3)]).unwrap();
    assert_eq!(id, GroupId(2));
    let nested = check(&after, &edit);
    assert_eq!(parents(&nested), [(1, Some(2)), (2, None)]);
    assert_eq!(
        stack(&nested),
        [
            s("B", None),
            s("A", Some(1)),
            s("C", Some(1)),
            s("D", Some(2))
        ]
    );
    assert_eq!(nested.next_group_name(), "Group 3");
}

#[test]
fn grouping_refuses_non_siblings_and_nothing() {
    let d = page(&[("A", None), ("B", Some(1)), ("C", Some(1))], &[(1, None)]);
    assert_eq!(group_items(&d, &[]), Err(GroupRefused::Empty));
    assert_eq!(
        group_items(&d, &[StackItem::Layer(9)]),
        Err(GroupRefused::Empty)
    );
    assert_eq!(
        group_items(&d, &[StackItem::Layer(0), StackItem::Layer(1)]),
        Err(GroupRefused::NotSiblings)
    );
    // Siblings inside a group: the new group nests in it.
    let (edit, id) = group_items(&d, &[StackItem::Layer(1), StackItem::Layer(2)]).unwrap();
    let after = check(&d, &edit);
    assert_eq!(after.group(id).unwrap().parent, Some(GroupId(1)));
}

#[test]
fn grouping_stops_at_four_levels() {
    // A layer three groups deep can be grouped (the new group is the fourth level)...
    let three = page(
        &[("A", Some(3)), ("B", None)],
        &[(1, None), (2, Some(1)), (3, Some(2))],
    );
    let (edit, id) = group_items(&three, &[StackItem::Layer(0)]).unwrap();
    let after = check(&three, &edit);
    assert_eq!(after.depth_of_group(id), 4);
    // ... a layer four deep cannot.
    assert_eq!(
        group_items(&after, &[StackItem::Layer(0)]),
        Err(GroupRefused::TooDeep)
    );
    // Grouping a group counts its subtree: g2 (with g3 inside) under g1 fits ...
    assert!(group_items(&three, &[StackItem::Group(GroupId(2))]).is_ok());
    // ... g2 with g3 and g4 inside does not.
    assert_eq!(
        group_items(&after, &[StackItem::Group(GroupId(2))]),
        Err(GroupRefused::TooDeep)
    );
    assert_eq!(
        GroupRefused::TooDeep.to_string(),
        "Groups can be nested 4 deep at most"
    );
}

#[test]
fn ungroup_moves_children_to_the_parent_in_place() {
    let d = page(
        &[("A", Some(2)), ("B", Some(1)), ("C", None)],
        &[(1, None), (2, Some(1))],
    );
    let after = check(&d, &ungroup(&d, GroupId(1)).unwrap());
    assert_eq!(stack(&after), [s("A", Some(2)), s("B", None), s("C", None)]);
    assert_eq!(parents(&after), [(2, None)]);
    assert!(ungroup(&d, GroupId(9)).is_none());
}

#[test]
fn delete_group_takes_its_layers_and_emptied_parents() {
    let d = page(
        &[("A", Some(2)), ("B", Some(2)), ("C", None)],
        &[(1, None), (2, Some(1))],
    );
    let after = check(&d, &delete_group(&d, GroupId(2)).unwrap());
    assert_eq!(stack(&after), [s("C", None)]);
    assert!(after.groups.is_empty(), "g1 had nothing else");
    let all = page(&[("A", Some(1)), ("B", Some(1))], &[(1, None)]);
    assert!(
        delete_group(&all, GroupId(1)).is_none(),
        "a page keeps a layer"
    );
}

#[test]
fn duplicates_get_copy_names_and_fresh_ids() {
    let mut d = page(
        &[("A", Some(1)), ("B", Some(2)), ("C", None)],
        &[(1, None), (2, Some(1))],
    );
    d.layers[0].locked = true;
    d.layers[0].strokes.push(line(1.0));
    let (edit, at) = duplicate_layer(&d, 0).unwrap();
    assert_eq!(at, 1);
    let after = check(&d, &edit);
    assert_eq!(after.layers[1].name, "A copy");
    assert_eq!(after.layers[1].group, Some(GroupId(1)));
    assert!(!after.layers[1].locked);
    assert_eq!(after.layers[1].strokes, d.layers[0].strokes);
    let (edit, _) = duplicate_layer(&after, 0).unwrap();
    assert_eq!(check(&after, &edit).layers[1].name, "A copy 2");

    let (edit, copy) = duplicate_group(&d, GroupId(1)).unwrap();
    assert_eq!(copy, GroupId(3));
    let after = check(&d, &edit);
    assert_eq!(
        stack(&after),
        [
            s("A", Some(1)),
            s("B", Some(2)),
            s("A", Some(3)),
            s("B", Some(4)),
            s("C", None)
        ]
    );
    assert_eq!(
        parents(&after),
        [(1, None), (2, Some(1)), (3, None), (4, Some(3))]
    );
    assert_eq!(after.group(copy).unwrap().name, "G1 copy");
    assert_eq!(after.layers[2].strokes, d.layers[0].strokes);
}

#[test]
fn moving_a_layer_up_steps_through_the_group_tree() {
    // Bottom first: A, B in g1 (with C in g2 on top of g1), D.
    let d = page(
        &[("A", None), ("B", Some(1)), ("C", Some(2)), ("D", None)],
        &[(1, None), (2, Some(1))],
    );
    // (c) A enters g1 at its bottom, staying at index 0.
    let (edit, at) = move_layer_up(&d, 0).unwrap();
    assert_eq!(at, 0);
    let a_in = check(&d, &edit);
    assert_eq!(a_in.layers[0].group, Some(GroupId(1)));
    // (b) A swaps with its sibling B.
    let (edit, at) = move_layer_up(&a_in, 0).unwrap();
    assert_eq!(at, 1);
    let swapped = check(&a_in, &edit);
    assert_eq!(stack(&swapped)[..2], [s("B", Some(1)), s("A", Some(1))]);
    // (c) again: A enters g2.
    let (edit, at) = move_layer_up(&swapped, 1).unwrap();
    assert_eq!(at, 1);
    let deeper = check(&swapped, &edit);
    assert_eq!(deeper.layers[1].group, Some(GroupId(2)));
    // (a) C, the top of g2, leaves it for g1, then g1 for the top level.
    let (edit, at) = move_layer_up(&d, 2).unwrap();
    assert_eq!(at, 2);
    let out = check(&d, &edit);
    assert_eq!(out.layers[2].group, Some(GroupId(1)));
    assert!(out.group(GroupId(2)).is_none(), "g2 lost its only layer");
    let (edit, _) = move_layer_up(&out, 2).unwrap();
    assert_eq!(check(&out, &edit).layers[2].group, None);
    // (d) The top layer goes nowhere.
    assert!(move_layer_up(&d, 3).is_none());
    assert!(move_layer_up(&d, 9).is_none());
}

#[test]
fn moving_a_layer_down_mirrors_up() {
    let d = page(
        &[("A", Some(2)), ("B", Some(1)), ("C", None), ("D", None)],
        &[(1, None), (2, Some(1))],
    );
    // (b) D swaps with C.
    let (edit, at) = move_layer_down(&d, 3).unwrap();
    assert_eq!(at, 2);
    check(&d, &edit);
    // (c) C enters g1 at its top.
    let (edit, at) = move_layer_down(&d, 2).unwrap();
    assert_eq!(at, 2);
    let c_in = check(&d, &edit);
    assert_eq!(c_in.layers[2].group, Some(GroupId(1)));
    // (c) B, a direct child of g1, enters g2 below it at its top.
    let (edit, _) = move_layer_down(&d, 1).unwrap();
    assert_eq!(check(&d, &edit).layers[1].group, Some(GroupId(2)));
    // (a) A, the bottom of g2 (and of g1), leaves g2.
    let (edit, at) = move_layer_down(&d, 0).unwrap();
    assert_eq!(at, 0);
    assert_eq!(check(&d, &edit).layers[0].group, Some(GroupId(1)));
    // (d) The bottom top-level layer goes nowhere.
    let flat = page(&[("A", None), ("B", None)], &[]);
    assert!(move_layer_down(&flat, 0).is_none());
}

#[test]
fn moving_groups_passes_layers_and_whole_groups_and_leaves_parents() {
    // Bottom first: A, g1 {B, C}, D, g2 {E}.
    let d = page(
        &[
            ("A", None),
            ("B", Some(1)),
            ("C", Some(1)),
            ("D", None),
            ("E", Some(2)),
        ],
        &[(1, None), (2, None)],
    );
    // Past the layer above.
    let after = check(&d, &move_group_up(&d, GroupId(1)).unwrap());
    assert_eq!(
        stack(&after),
        [
            s("A", None),
            s("D", None),
            s("B", Some(1)),
            s("C", Some(1)),
            s("E", Some(2))
        ]
    );
    // Past the group above.
    let after2 = check(&after, &move_group_up(&after, GroupId(1)).unwrap());
    assert_eq!(
        stack(&after2),
        [
            s("A", None),
            s("D", None),
            s("E", Some(2)),
            s("B", Some(1)),
            s("C", Some(1))
        ]
    );
    // At the top level's top: nowhere to go.
    assert!(move_group_up(&after2, GroupId(1)).is_none());
    // Down past the group below, then the layers below.
    let down = check(&after2, &move_group_down(&after2, GroupId(1)).unwrap());
    assert_eq!(stack(&down), stack(&after));
    let down2 = check(&down, &move_group_down(&down, GroupId(1)).unwrap());
    assert_eq!(stack(&down2), stack(&d));
    let down3 = check(&down2, &move_group_down(&down2, GroupId(1)).unwrap());
    assert_eq!(
        stack(&down3)[..3],
        [s("B", Some(1)), s("C", Some(1)), s("A", None)]
    );
    assert!(move_group_down(&down3, GroupId(1)).is_none());
    // A nested group at its parent's edge leaves the parent.
    let nested = page(
        &[("A", Some(2)), ("B", Some(1))],
        &[(1, None), (2, Some(1))],
    );
    let out = check(&nested, &move_group_down(&nested, GroupId(2)).unwrap());
    assert_eq!(parents(&out), [(1, None), (2, None)]);
    let up = check(&nested, &move_group_up(&nested, GroupId(2)).unwrap());
    assert_eq!(stack(&up), [s("B", Some(1)), s("A", Some(2))]);
}

#[test]
fn moving_out_of_a_group_lands_just_above_it() {
    let d = page(
        &[("A", Some(1)), ("B", Some(1)), ("C", Some(1)), ("D", None)],
        &[(1, None)],
    );
    let (edit, at) = move_out_of_group(&d, StackItem::Layer(0)).unwrap();
    assert_eq!(at, Some(2));
    let after = check(&d, &edit);
    assert_eq!(
        stack(&after),
        [s("B", Some(1)), s("C", Some(1)), s("A", None), s("D", None)]
    );
    // The last layer out takes the group with it.
    let single = page(&[("A", Some(1)), ("B", None)], &[(1, None)]);
    let (edit, _) = move_out_of_group(&single, StackItem::Layer(0)).unwrap();
    assert!(check(&single, &edit).groups.is_empty());
    // A group out of its parent.
    let nested = page(
        &[("A", Some(2)), ("B", Some(1))],
        &[(1, None), (2, Some(1))],
    );
    let (edit, at) = move_out_of_group(&nested, StackItem::Group(GroupId(2))).unwrap();
    assert_eq!(at, None);
    let out = check(&nested, &edit);
    assert_eq!(stack(&out), [s("B", Some(1)), s("A", Some(2))]);
    assert_eq!(parents(&out), [(1, None), (2, None)]);
    assert!(move_out_of_group(&d, StackItem::Layer(3)).is_none());
}

#[test]
fn moving_into_a_group_puts_the_layer_on_its_top() {
    let mut d = page(
        &[("A", None), ("B", Some(1)), ("C", Some(1)), ("D", None)],
        &[(1, None)],
    );
    let (edit, at) = move_into_group(&d, 0, GroupId(1)).unwrap();
    assert_eq!(at, 2);
    assert_eq!(
        stack(&check(&d, &edit)),
        [
            s("B", Some(1)),
            s("C", Some(1)),
            s("A", Some(1)),
            s("D", None)
        ]
    );
    let (edit, at) = move_into_group(&d, 3, GroupId(1)).unwrap();
    assert_eq!(at, 3);
    assert_eq!(check(&d, &edit).layers[3].group, Some(GroupId(1)));
    // Already its top: nothing to do. Locked: refused.
    assert!(move_into_group(&d, 2, GroupId(1)).is_none());
    d.layers[0].locked = true;
    assert!(move_into_group(&d, 0, GroupId(1)).is_none());
    assert!(move_into_group(&d, 9, GroupId(1)).is_none());
}

#[test]
fn merge_down_refuses_what_it_cannot_do_exactly() {
    let mut d = page(
        &[("A", None), ("B", Some(1)), ("C", Some(1)), ("D", None)],
        &[(1, None)],
    );
    for l in &mut d.layers {
        l.strokes.push(line(1.0));
    }
    assert_eq!(merge_down(&d, 0), Err(MergeRefused::NoLayerBelow));
    assert_eq!(
        merge_down(&d, 1),
        Err(MergeRefused::NoLayerBelow),
        "B is g1's bottom"
    );
    assert_eq!(
        merge_down(&d, 3),
        Err(MergeRefused::NoLayerBelow),
        "C is in g1"
    );
    assert!(can_merge_down(&d, 2).is_ok());
    let mut x = d.clone();
    x.layers[1].visible = false;
    assert_eq!(merge_down(&x, 2), Err(MergeRefused::Hidden));
    let mut x = d.clone();
    x.layers[2].locked = true;
    assert_eq!(merge_down(&x, 2), Err(MergeRefused::Locked));
    let mut x = d.clone();
    x.layers[2].strokes.push(eraser());
    assert_eq!(merge_down(&x, 2), Err(MergeRefused::Eraser));
    let mut x = d.clone();
    x.layers[1].opacity = 0.0;
    assert_eq!(merge_down(&x, 2), Err(MergeRefused::ZeroOpacity));
}

#[test]
fn merge_down_scales_the_upper_strokes_by_the_opacity_ratio() {
    let mut d = page(&[("Low", None), ("High", None)], &[]);
    d.layers[0].opacity = 0.8;
    d.layers[0].strokes.push(line(1.0));
    d.layers[1].opacity = 0.4;
    d.layers[1].strokes.push(line(0.5));
    d.layers[1].strokes.push(line(1.0));
    let after = check(&d, &merge_down(&d, 1).unwrap());
    assert_eq!(after.layers.len(), 1);
    let l = &after.layers[0];
    assert_eq!(l.name, "Low");
    assert_eq!(l.opacity, 0.8);
    let opacities: Vec<f32> = l.strokes.iter().map(|s| s.opacity).collect();
    assert_eq!(opacities, [1.0, 0.25, 0.5]);
    // An upper layer more opaque than the lower one: the merged layer takes its opacity and
    // the lower layer's strokes are scaled down instead, so nothing is clamped.
    d.layers[1].opacity = 1.0;
    let after = check(&d, &merge_down(&d, 1).unwrap());
    let l = &after.layers[0];
    assert_eq!(l.opacity, 1.0);
    let opacities: Vec<f32> = l.strokes.iter().map(|s| s.opacity).collect();
    assert_eq!(opacities, [0.8, 0.5, 1.0]);
}

/// A stroke from (`x0`, `y0`) to (`x1`, `y1`).
fn segment(x0: f32, y0: f32, x1: f32, y1: f32) -> Stroke {
    let mut s = Stroke {
        points: vec![StrokePoint::new(x0, y0, 1.0), StrokePoint::new(x1, y1, 1.0)],
        size: 6.0,
        ..line(1.0)
    };
    s.quantize();
    s
}

#[test]
fn merging_an_opaque_layer_onto_a_translucent_one_looks_the_same() {
    // Strokes that do not overlap: the merge must not change a pixel (beyond rounding).
    for (low, high) in [(0.2, 1.0), (1.0, 0.3), (0.5, 0.5), (0.25, 0.75)] {
        let mut d = page(&[("Low", None), ("High", None)], &[]);
        d.layers[0].opacity = low;
        d.layers[0].strokes.push(segment(10.0, 20.0, 90.0, 20.0));
        d.layers[1].opacity = high;
        d.layers[1].strokes.push(segment(10.0, 70.0, 90.0, 70.0));
        let before = crate::export::render_flat(&d, 1.0, true).unwrap();
        let after = check(&d, &merge_down(&d, 1).unwrap());
        let merged = crate::export::render_flat(&after, 1.0, true).unwrap();
        let worst = before
            .data()
            .iter()
            .zip(merged.data())
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap_or(0);
        assert!(worst <= 2, "{low} under {high}: a channel moved by {worst}");
    }
}

#[test]
fn flatten_bakes_visible_layers_and_drops_hidden_ones() {
    // g1 (opacity 0.5) { A, g2 (opacity 0.5) { B, C hidden }, g3 hidden { D } }, E on top.
    let mut d = page(
        &[
            ("A", Some(1)),
            ("B", Some(2)),
            ("C", Some(2)),
            ("D", Some(3)),
            ("E", None),
        ],
        &[(1, None), (2, Some(1)), (3, Some(1))],
    );
    for l in &mut d.layers {
        l.strokes.push(line(1.0));
    }
    d.groups[0].opacity = 0.5;
    d.groups[1].opacity = 0.5;
    d.groups[2].visible = false;
    d.layers[2].visible = false;
    d.layers[1].opacity = 0.5;
    assert_eq!(
        can_flatten_group(&d, GroupId(1)),
        Ok(2),
        "C and D are discarded"
    );
    let (edit, at) = flatten_group(&d, GroupId(1)).unwrap();
    assert_eq!(at, 0);
    let after = check(&d, &edit);
    assert_eq!(stack(&after), [s("G1", None), s("E", None)]);
    assert!(after.groups.is_empty());
    let flat = &after.layers[0];
    assert_eq!(flat.opacity, 0.5, "the group's opacity becomes the layer's");
    let opacities: Vec<f32> = flat.strokes.iter().map(|s| s.opacity).collect();
    // A at 1; B at its layer's 0.5 times g2's 0.5.
    assert_eq!(opacities, [1.0, 0.25]);
    // Refusals.
    let mut x = d.clone();
    x.layers[1].locked = true;
    assert_eq!(flatten_group(&x, GroupId(1)), Err(MergeRefused::Locked));
    let mut x = d.clone();
    x.layers[1].strokes.push(eraser());
    assert_eq!(flatten_group(&x, GroupId(1)), Err(MergeRefused::Eraser));
    let mut x = d.clone();
    x.layers[0].strokes.push(eraser());
    assert!(
        flatten_group(&x, GroupId(1)).is_ok(),
        "the bottom layer may erase"
    );
    // A hidden group's own visibility does not hide its layers from flattening: D shows.
    let (edit, _) = flatten_group(&d, GroupId(3)).unwrap();
    let g3 = check(&d, &edit);
    assert_eq!(g3.layers[3].name, "G3");
    assert!(!g3.layers[3].visible);
    assert_eq!(g3.layers[3].group, Some(GroupId(1)));
}

#[test]
fn flattening_a_nested_group_keeps_it_in_its_parent() {
    let mut d = page(
        &[("A", Some(1)), ("B", Some(2)), ("C", Some(2))],
        &[(1, None), (2, Some(1))],
    );
    d.groups[1].visible = false;
    let (edit, at) = flatten_group(&d, GroupId(2)).unwrap();
    assert_eq!(at, 1);
    let after = check(&d, &edit);
    assert_eq!(stack(&after), [s("A", Some(1)), s("G2", Some(1))]);
    assert!(
        !after.layers[1].visible,
        "the hidden group gives a hidden layer"
    );
    let mut hidden = d.clone();
    hidden.layers[1].visible = false;
    hidden.layers[2].visible = false;
    assert_eq!(
        flatten_group(&hidden, GroupId(2)),
        Err(MergeRefused::NothingVisible)
    );
}
