//! Unit tests of `changes`: the element ids of a model with their names, and a changed attribute
//! in words.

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

fn change(key: &str, before: &str, after: &str) -> AttrChange {
    let text = |t: &str| (!t.is_empty()).then(|| std::sync::Arc::from(t));
    AttrChange {
        key: std::sync::Arc::from(key),
        before: text(before),
        after: text(after),
    }
}

#[test]
fn a_list_that_gained_items_says_what_was_added() {
    assert_eq!(
        attr(
            &change(
                "config",
                "DATABASE_URL, JWT_SECRET, PORT",
                "DATABASE_URL, JWT_SECRET, PORT, REDIS_URL, STRIPE_SECRET_KEY, STRIPE_WEBHOOK_SECRET"
            ),
            &[]
        ),
        "Config names: added REDIS_URL, STRIPE_SECRET_KEY, STRIPE_WEBHOOK_SECRET"
    );
}

#[test]
fn a_list_that_lost_items_says_what_was_removed() {
    assert_eq!(
        attr(&change("ports", "3000, 9229", "3000"), &[]),
        "Ports: removed 9229"
    );
    assert_eq!(
        attr(&change("ports", "9229", ""), &[]),
        "Ports: removed 9229"
    );
}

#[test]
fn a_list_that_gained_and_lost_items_says_both() {
    assert_eq!(
        attr(
            &change("config", "DATABASE_URL, PORT", "DATABASE_URL, REDIS_URL"),
            &[]
        ),
        "Config names: added REDIS_URL · removed PORT"
    );
}

#[test]
fn a_list_whose_items_only_changed_order_and_a_single_value_read_before_and_after() {
    assert_eq!(
        attr(&change("ports", "3000, 9229", "9229, 3000"), &[]),
        "Ports: 3000, 9229 → 9229, 3000"
    );
    assert_eq!(
        attr(&change("image", "postgres:15", "postgres:16"), &[]),
        "Image: postgres:15 → postgres:16"
    );
}

#[test]
fn the_items_of_a_list_name_parts_instead_of_their_ids() {
    let names = vec![("ctr:compose/worker".to_owned(), "worker".to_owned())];
    assert_eq!(
        attr(
            &change("deployments", "", "ctr:compose/worker on fly.io in ams"),
            &names
        ),
        "Deployments: added worker on fly.io in ams"
    );
}
