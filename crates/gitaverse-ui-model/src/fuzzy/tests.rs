//! `apps/desktop/src/model/model.test.ts`, `describe('fuzzy')`.

use super::*;

#[test]
fn scores_subsequences_with_consecutive_and_word_start_bonuses() {
    assert_eq!(fuzzy_score("Push", ""), Some(0));
    assert_eq!(fuzzy_score("Push", "xyz"), None);
    assert!(fuzzy_score("Push", "push") > fuzzy_score("Pop latest stash", "ps"));
    assert_eq!(
        fuzzy_score("git push", "g p"),
        fuzzy_score("git push", "gp")
    );
    assert_eq!(fuzzy_score("feature/oauth", "o"), Some(3));
}

#[test]
fn filters_ranks_and_limits() {
    let items = ["Fetch all remotes", "Pull", "Push", "Pop latest stash"].map(str::to_owned);
    assert_eq!(fuzzy_filter(&items, "", String::as_str, FUZZY_LIMIT), items);
    assert_eq!(
        fuzzy_filter(&items, "pu", String::as_str, FUZZY_LIMIT)[..2],
        ["Pull", "Push"]
    );
    assert_eq!(
        fuzzy_filter(&items, "zz", String::as_str, FUZZY_LIMIT),
        Vec::<String>::new()
    );
    assert_eq!(fuzzy_filter(&items, "", String::as_str, 2).len(), 2);
}
