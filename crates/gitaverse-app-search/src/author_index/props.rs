//! Port of the `groupAuthors properties` of `search/search.prop.test.ts` (the `SearchIndex`
//! properties are in `tests/search_props.rs`).

use std::collections::HashSet;

use proptest::prelude::*;

use super::*;

fn name() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("Ann"),
        Just("ann"),
        Just("ANN"),
        Just("Bob"),
        Just("Cy Lee"),
        Just("cy  lee"),
        Just(""),
        Just("Dee"),
    ]
    .prop_map(str::to_owned)
}

fn email() -> impl Strategy<Value = String> {
    prop_oneof![
        Just("a@x.org"),
        Just("A@X.org"),
        Just("b@x.org"),
        Just("c@x.org"),
        Just("c2@x.org"),
        Just(""),
        Just("d@x.org"),
    ]
    .prop_map(str::to_owned)
}

fn samples() -> impl Strategy<Value = Vec<AuthorSample>> {
    proptest::collection::vec(
        (name(), email(), 1u64..=20, 0i64..=1000).prop_map(|(name, email, commits, last_time)| {
            AuthorSample {
                identity: Identity { name, email },
                commits,
                last_time,
            }
        }),
        0..=30,
    )
}

/// A group without `identities`: key, name, e-mails, commits, last time, filter.
type Stripped = (String, String, Vec<String>, u64, i64, Vec<String>);

/// The group without `identities` (their order follows the sample order of equal spellings).
fn strip(g: &AuthorGroup) -> Stripped {
    (
        g.key.clone(),
        g.name.clone(),
        g.emails.clone(),
        g.commits,
        g.last_time,
        g.filter.clone(),
    )
}

fn stripped(list: &[AuthorSample]) -> Vec<Stripped> {
    group_authors(list).iter().map(strip).collect()
}

proptest! {
    #[test]
    fn does_not_depend_on_the_order_of_the_samples(list in samples(), seed in any::<i64>()) {
        let mut shuffled = list.clone();
        let key = |s: &AuthorSample| {
            (i64::try_from(s.commits).unwrap_or(0).wrapping_mul(31).wrapping_add(seed)).rem_euclid(7)
        };
        shuffled.sort_by(|a, b| key(a).cmp(&key(b)).then(a.last_time.cmp(&b.last_time)));
        prop_assert_eq!(stripped(&shuffled), stripped(&list));
        let mut reversed = list.clone();
        reversed.reverse();
        prop_assert_eq!(stripped(&reversed), stripped(&list));
    }

    #[test]
    fn keeps_every_commit_exactly_once_and_never_shares_an_address_between_groups(
        list in samples(),
    ) {
        let groups = group_authors(&list);
        prop_assert_eq!(
            groups.iter().map(|g| g.commits).sum::<u64>(),
            list.iter().map(|s| s.commits).sum::<u64>()
        );
        let mut seen = HashSet::new();
        for g in &groups {
            for e in &g.emails {
                prop_assert!(seen.insert(e.clone()));
            }
        }
        for g in &groups {
            prop_assert!(!g.filter.is_empty());
        }
    }
}
