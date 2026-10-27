//! Port of the pure cases of `search/author-index.test.ts` (`key helpers`, `groupAuthors`,
//! `resolveTeam`); the `AuthorIndex` cases need test sessions and are in
//! `tests/author_index.rs`.

use super::*;

fn sample(name: &str, email: &str, commits: u64, last_time: i64) -> AuthorSample {
    AuthorSample {
        identity: Identity {
            name: name.to_owned(),
            email: email.to_owned(),
        },
        commits,
        last_time,
    }
}

fn s1(name: &str, email: &str) -> AuthorSample {
    sample(name, email, 1, 0)
}

// --- key helpers ---------------------------------------------------------------------------------

#[test]
fn normalises_e_mails_and_names() {
    assert_eq!(email_key("  Ann@Example.COM "), "ann@example.com");
    assert_eq!(name_key("  Ann   B.  Smith "), "ann b. smith");
    assert_eq!(name_key("Cafe\u{301}"), name_key("Caf\u{e9}"));
    assert_eq!(email_key(""), "");
}

#[test]
fn escapes_regular_expression_characters_for_both_dialects() {
    assert_eq!(escape_regex("a+b@x.org"), "a[+]b@x[.]org");
    assert_eq!(
        escape_regex("^$.|?*+()[]{}\\"),
        "\\^[$][.][|][?][*][+][(][)][[][]][{][}][\\]"
    );
    assert_eq!(escape_regex("plain-text_1"), "plain-text_1");
}

// --- groupAuthors --------------------------------------------------------------------------------

#[test]
fn groups_e_mails_that_differ_only_in_case() {
    let g = group_authors(&[
        sample("Ann", "ann@example.com", 3, 0),
        sample("Ann", "ANN@Example.com", 2, 0),
        sample("Bob", "bob@example.com", 1, 0),
    ]);
    let got: Vec<(&str, u64, Vec<&str>)> = g
        .iter()
        .map(|x| {
            (
                x.name.as_str(),
                x.commits,
                x.emails.iter().map(String::as_str).collect(),
            )
        })
        .collect();
    assert_eq!(
        got,
        [
            ("Ann", 5, vec!["ann@example.com"]),
            ("Bob", 1, vec!["bob@example.com"])
        ]
    );
}

#[test]
fn groups_different_addresses_used_under_one_name_ignoring_case_and_spacing() {
    let g = group_authors(&[
        sample("Ann Smith", "ann@home.org", 2, 0),
        sample("ann  smith", "asmith@work.com", 5, 0),
        sample("Cy", "cy@x.org", 1, 0),
    ]);
    assert_eq!(g.len(), 2);
    assert_eq!(g[0].emails, ["ann@home.org", "asmith@work.com"]);
    assert_eq!(g[0].commits, 7);
    assert_eq!(g[0].key, "ann@home.org");
}

#[test]
fn merges_transitively_name_links_one_address_address_links_another_name() {
    let g = group_authors(&[
        s1("A", "a@x.org"),
        s1("A", "shared@x.org"),
        s1("B", "shared@x.org"),
        s1("B", "b@x.org"),
    ]);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].emails, ["a@x.org", "b@x.org", "shared@x.org"]);
}

#[test]
fn chooses_the_display_name_by_commit_count_then_recency_then_order() {
    assert_eq!(
        group_authors(&[sample("ann", "a@x", 1, 0), sample("Ann", "a@x", 4, 0)])[0].name,
        "Ann"
    );
    assert_eq!(
        group_authors(&[
            sample("A. Lee", "a@x", 2, 100),
            sample("Alex Lee", "a@x", 2, 200)
        ])[0]
            .name,
        "Alex Lee"
    );
    assert_eq!(
        group_authors(&[sample("Zed", "a@x", 1, 5), sample("Abe", "a@x", 1, 5)])[0].name,
        "Abe"
    );
}

#[test]
fn reports_the_newest_commit_time_and_every_spelling() {
    let g = group_authors(&[sample("Ann", "a@x", 1, 10), sample("ANN", "A@x", 1, 30)]);
    assert_eq!(g[0].last_time, 30);
    assert_eq!(g[0].identities.len(), 2);
}

#[test]
fn adds_up_identical_spellings() {
    let g = group_authors(&[sample("Ann", "a@x", 2, 0), sample("Ann", "a@x", 3, 0)]);
    assert_eq!(g.len(), 1);
    assert_eq!(g[0].commits, 5);
    assert_eq!(g[0].identities.len(), 1);
}

#[test]
fn orders_groups_by_commits_then_name_then_key() {
    let g = group_authors(&[
        sample("beta", "b@x", 2, 0),
        sample("Alpha", "a@x", 2, 0),
        sample("top", "t@x", 9, 0),
    ]);
    let names: Vec<&str> = g.iter().map(|x| x.name.as_str()).collect();
    assert_eq!(names, ["top", "Alpha", "beta"]);
}

#[test]
fn builds_filter_patterns_from_the_raw_e_mail_spellings_escaped() {
    let g = group_authors(&[s1("Ann", "ann+git@x.org"), s1("Ann", "Ann+Git@X.org")]);
    assert_eq!(g[0].filter, ["<Ann[+]Git@X[.]org>", "<ann[+]git@x[.]org>"]);
}

#[test]
fn copes_with_empty_names_and_empty_e_mails() {
    let g = group_authors(&[
        sample("", "ghost@x.org", 1, 0),
        sample("Ann", "", 2, 0),
        sample("Ann", "ann@x.org", 1, 0),
        sample("", "", 1, 0),
    ]);
    // Ann with and without an address are one person; the anonymous pair stays separate.
    let mut commits: Vec<u64> = g.iter().map(|x| x.commits).collect();
    commits.sort_unstable();
    assert_eq!(commits, [1, 1, 3]);
    let ann = g.iter().find(|x| x.name == "Ann").expect("Ann");
    assert_eq!(ann.emails, ["ann@x.org"]);
    let no_email = &group_authors(&[s1("Solo", "")])[0];
    assert_eq!(no_email.key, "name:solo");
    assert_eq!(no_email.filter, ["^Solo [<]"]);
}

#[test]
fn returns_no_groups_for_no_samples() {
    assert!(group_authors(&[]).is_empty());
}

#[test]
fn does_not_merge_people_whose_names_differ_only_beyond_case() {
    assert_eq!(
        group_authors(&[s1("Ann Lee", "a@x"), s1("Ann Leigh", "b@x")]).len(),
        2
    );
}

// --- resolveTeam ---------------------------------------------------------------------------------

fn team_groups() -> Vec<AuthorGroup> {
    group_authors(&[
        sample("Ann Smith", "ann@x.org", 5, 0),
        sample("Bob", "bob@x.org", 3, 0),
        sample("Cy", "cy@x.org", 1, 0),
    ])
}

fn team(name: &str, members: &[&str]) -> AuthorTeam {
    AuthorTeam {
        id: "t".to_owned(),
        name: name.to_owned(),
        members: members.iter().map(|m| (*m).to_owned()).collect(),
    }
}

#[test]
fn selects_the_groups_with_a_member_by_e_mail_or_name_ignoring_case() {
    let t = resolve_team(
        &team("Core", &["BOB@x.org", " ann  smith "]),
        &team_groups(),
    );
    let names: Vec<&str> = t.authors.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["Ann Smith", "Bob"]);
    assert_eq!(t.commits, 8);
    assert_eq!(t.filter, ["<ann@x[.]org>", "<bob@x[.]org>"]);
}

#[test]
fn is_empty_for_unknown_members() {
    let t = resolve_team(&team("Nobody", &["zed@x.org"]), &team_groups());
    assert!(t.authors.is_empty());
    assert_eq!(t.commits, 0);
    assert!(t.filter.is_empty());
}
