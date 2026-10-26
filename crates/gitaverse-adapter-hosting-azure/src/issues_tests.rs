//! Port of the WIQL cases of `issues.test.ts` (the provider-level cases are in
//! `tests/issues.rs`).

use gitaverse_ports::{HostedIssueQuery, HostedIssueStateFilter};
use proptest::prelude::*;

use crate::issues::{build_wiql, wiql_string};

fn query(state: Option<HostedIssueStateFilter>) -> HostedIssueQuery {
    HostedIssueQuery {
        state,
        ..HostedIssueQuery::default()
    }
}

#[test]
fn quotes_string_literals_by_doubling_single_quotes() {
    assert_eq!(wiql_string("O'Brien"), "'O''Brien'");
    assert_eq!(wiql_string("'; DROP --"), "'''; DROP --'");
}

#[test]
fn builds_the_open_closed_and_all_queries() {
    assert_eq!(
        build_wiql(&query(None)),
        "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.StateCategory] IN ('Proposed', 'InProgress') ORDER BY [System.ChangedDate] DESC"
    );
    assert!(
        build_wiql(&query(Some(HostedIssueStateFilter::Closed)))
            .contains("IN ('Resolved', 'Completed', 'Removed')")
    );
    assert!(!build_wiql(&query(Some(HostedIssueStateFilter::All))).contains("StateCategory"));
}

#[test]
fn adds_assignee_author_labels_and_search_as_quoted_literals_at_me_unquoted() {
    let q = build_wiql(&HostedIssueQuery {
        state: Some(HostedIssueStateFilter::All),
        assignee: Some("O'Brien".into()),
        author: Some("@ME".into()),
        labels: vec!["a".into(), "b'c".into()],
        search: Some(" crash ".into()),
        ..HostedIssueQuery::default()
    });
    assert!(q.contains("[System.AssignedTo] = 'O''Brien'"));
    assert!(q.contains("[System.CreatedBy] = @Me"));
    assert!(q.contains("[System.Tags] CONTAINS 'a' AND [System.Tags] CONTAINS 'b''c'"));
    assert!(q.contains("[System.Title] CONTAINS 'crash'"));
    let blank = HostedIssueQuery {
        search: Some("   ".into()),
        ..HostedIssueQuery::default()
    };
    assert!(!build_wiql(&blank).contains("Title"));
}

/// `q.replace(/'(?:[^']|'')*'/g, "''")`: every well-formed literal emptied.
fn strip_literals(q: &str) -> String {
    let mut out = String::new();
    let mut chars = q.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\'' {
            out.push(c);
            continue;
        }
        // Inside a literal: `''` is an escaped quote, a lone `'` ends it.
        loop {
            match chars.next() {
                Some('\'') if chars.peek() == Some(&'\'') => {
                    chars.next();
                }
                Some('\'') | None => break,
                Some(_) => {}
            }
        }
        out.push_str("''");
    }
    out
}

proptest! {
    #[test]
    fn keeps_every_user_value_inside_a_string_literal(s in any::<String>()) {
        let q = build_wiql(&HostedIssueQuery {
            state: Some(HostedIssueStateFilter::All),
            assignee: Some(s.clone()),
            search: Some(format!("{s}x")),
            labels: vec![s.clone()],
            ..HostedIssueQuery::default()
        });
        prop_assume!(s.to_lowercase() != "@me");
        // Removing all well-formed literals must leave no stray user text behind.
        prop_assert_eq!(
            strip_literals(&q),
            "SELECT [System.Id] FROM WorkItems WHERE [System.TeamProject] = @project AND [System.AssignedTo] = '' AND [System.Tags] CONTAINS '' AND [System.Title] CONTAINS '' ORDER BY [System.ChangedDate] DESC"
        );
    }
}
