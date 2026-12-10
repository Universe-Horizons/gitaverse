//! Unit tests of `changes`: element ids in the values of the diff become names.

use super::*;

fn names() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = [
        ("ctr:a#api", "api"),
        ("ctr:a#api-admin", "admin console"),
        ("ctr:compose#db", "db"),
        ("ent:prisma#order", "Order"),
    ]
    .into_iter()
    .map(|(id, name)| (id.to_owned(), name.to_owned()))
    .collect();
    // `id_names` gives them longest first.
    out.sort_by(|a, b| b.0.len().cmp(&a.0.len()).then_with(|| a.0.cmp(&b.0)));
    out
}

#[test]
fn the_longest_id_wins() {
    assert_eq!(
        with_names("ctr:a#api-admin on Fly.io, ctr:a#api on Fly.io", &names()),
        "admin console on Fly.io, api on Fly.io"
    );
}

#[test]
fn an_id_is_read_at_the_start_and_after_a_separator() {
    assert_eq!(
        with_names(
            "ctr:compose#db,ctr:a#api;ctr:a#api (ctr:compose#db)",
            &names()
        ),
        "db,api;api (db)"
    );
    assert_eq!(
        with_names("id: pk; order: ent:prisma#order.id", &names()),
        "id: pk; order: Order.id"
    );
    // Inside a word it is not an id.
    assert_eq!(
        with_names("xctr:a#api and see:ctr:a#api", &names()),
        "xctr:a#api and see:ctr:a#api"
    );
}

#[test]
fn an_unknown_id_is_left_alone() {
    assert_eq!(
        with_names("ctr:zz#queue on Docker Compose, ctr:a#api", &names()),
        "ctr:zz#queue on Docker Compose, api"
    );
    assert_eq!(with_names("", &names()), "");
}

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
