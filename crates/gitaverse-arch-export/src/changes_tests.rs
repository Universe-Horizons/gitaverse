//! Unit tests of `changes`: the element ids of a model with their names.

use super::*;

#[test]
fn the_ids_of_a_model_come_longest_first_with_their_names() {
    let mut model = ArchModel::default();
    model.system.name = std::sync::Arc::from("shop");
    let ids = id_names(&model);
    assert!(ids.contains(&("sys:system".to_owned(), "shop".to_owned())));
    assert!(ids.windows(2).all(|w| match w {
        [a, b] => a.0.len() >= b.0.len(),
        _ => true,
    }));
}
