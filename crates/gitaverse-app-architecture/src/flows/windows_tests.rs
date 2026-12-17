//! Window choice: the sources, the merge, the caps, the order and the line cleaning.

use std::fmt::Write as _;

use super::*;
use crate::flows::tests::{
    CHECKOUT, ORDERS, WEBHOOKS, api, db, ev, relation, shop_model, stripe, user,
};

#[test]
fn context_merging_and_the_cap_make_the_spans() {
    // One cited line: twelve lines around it, clamped to the file.
    assert_eq!(spans(&[(20, 20)], 100), [(8, 32)]);
    assert_eq!(spans(&[(3, 3)], 10), [(1, 10)]);
    // Two that touch merge; two apart stay apart.
    assert_eq!(spans(&[(20, 20), (45, 45)], 100), [(8, 57)]);
    assert_eq!(spans(&[(20, 20), (46, 46)], 100), [(8, 32), (34, 58)]);
    assert_eq!(spans(&[(20, 20), (47, 47)], 300), [(8, 32), (35, 59)]);
    // A merge never passes the cap: the next window starts after the cut one.
    let chain: Vec<(u32, u32)> = (0..10).map(|i| (20 + i * 20, 20 + i * 20)).collect();
    let out = spans(&chain, 1_000);
    assert!(out.iter().all(|(s, e)| e - s < MAX_WINDOW_LINES), "{out:?}");
    assert!(out.windows(2).all(|w| w[1].0 == w[0].1 + 1), "{out:?}");
    assert_eq!(out.first().map(|w| w.0), Some(8));
    assert_eq!(out.last().map(|w| w.1), Some(212));
    // A cited range longer than the cap is cut.
    assert_eq!(spans(&[(50, 400)], 1_000), [(38, 157)]);
    // Order of the input does not matter; out-of-file lines are dropped or clamped.
    assert_eq!(
        spans(&[(45, 45), (20, 20)], 100),
        spans(&[(20, 20), (45, 45)], 100)
    );
    assert_eq!(spans(&[(500, 500)], 100), []);
    assert_eq!(spans(&[(95, 120)], 100), [(83, 100)]);
    assert_eq!(spans(&[(1, 1)], 0), []);
}

#[test]
fn a_window_over_a_whole_short_file_says_so() {
    let short = text_of(6);
    let w = windows_of(&Arc::from("queue.ts"), &api(), &short, &[(3, 3)]);
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].start, w[0].len()), (1, 6));
    assert!(
        w[0].whole_file,
        "lines 1-6 of a 6-line file are the whole file"
    );
    let long = text_of(200);
    let w = windows_of(&Arc::from("orders.ts"), &api(), &long, &[(100, 100)]);
    assert_eq!(w.len(), 1);
    assert_eq!((w[0].start, w[0].end()), (88, 112));
    assert!(
        !w[0].whole_file,
        "a window in a 200-line file is not the whole file"
    );
    // A window from line 1 that stops before the end is not whole either.
    let w = windows_of(&Arc::from("head.ts"), &api(), &long, &[(1, 1)]);
    assert_eq!((w[0].start, w[0].end()), (1, 13));
    assert!(!w[0].whole_file);
}

fn text_of(n: u32) -> String {
    (1..=n).fold(String::new(), |mut out, i| {
        let _ = writeln!(out, "line {i}");
        out
    })
}

#[test]
fn windows_hold_the_lines_cut_and_cleaned() {
    let long = "x".repeat(MAX_LINE_CHARS + 50);
    let text = format!("one\r\ntwo\u{0}\u{2028}three\n{long}\nfour\tfive\n");
    let w = windows_of(&Arc::from("a.ts"), &api(), &text, &[(1, 1)]);
    assert_eq!(w.len(), 1);
    assert_eq!(w[0].start, 1);
    assert_eq!(w[0].len(), 4);
    assert_eq!(w[0].end(), 4);
    assert_eq!(w[0].lines[0], "one");
    assert_eq!(w[0].lines[1], "two  three");
    assert_eq!(w[0].lines[2].chars().count(), MAX_LINE_CHARS);
    assert_eq!(w[0].lines[3], "four\tfive", "a tab stays");
    // "1 one\n2 two  three\n..." as the prompt writes it.
    let expected: u64 = w[0]
        .lines
        .iter()
        .enumerate()
        .map(|(i, l)| u64::try_from(format!("{} {l}\n", i + 1).len()).unwrap())
        .sum();
    assert_eq!(w[0].bytes(), expected);
    assert_eq!(
        windows_of(&Arc::from("a.ts"), &api(), "", &[(1, 1)]).len(),
        0
    );
}

#[test]
fn the_sources_are_entry_points_and_window_relations_in_source_code() {
    let cited = cited(&shop_model());
    let got: Vec<(&str, &str, u32, u32)> = cited
        .iter()
        .map(|c| (&*c.path, c.container.as_str(), c.start, c.end))
        .collect();
    let a = api();
    assert_eq!(
        got,
        [
            (CHECKOUT, a.as_str(), 10, 10),
            (CHECKOUT, a.as_str(), 12, 12),
            (ORDERS, a.as_str(), 20, 20),
            (ORDERS, a.as_str(), 30, 30),
            (ORDERS, a.as_str(), 150, 150),
            (WEBHOOKS, a.as_str(), 6, 6),
            (WEBHOOKS, a.as_str(), 9, 9),
        ]
    );
}

#[test]
fn no_window_from_a_pipeline_a_workflow_file_a_manifest_a_use_or_evidence_without_lines() {
    let mut model = shop_model();
    model.containers.retain(|c| c.id == db());
    let mut whole = ev("services/api/src/server.ts", 1);
    whole.lines = None;
    model.relations = vec![
        relation(&api(), &stripe(), RelationKind::Calls, vec![whole]),
        relation(
            &api(),
            &stripe(),
            RelationKind::Calls,
            vec![ev(".github/workflows/deploy.yml", 3)],
        ),
        relation(
            &api(),
            &stripe(),
            RelationKind::Calls,
            vec![ev(".gitlab-ci.yml", 3)],
        ),
        relation(
            &api(),
            &stripe(),
            RelationKind::Calls,
            vec![ev("services/api/package.json", 3)],
        ),
        relation(
            &api(),
            &stripe(),
            RelationKind::Calls,
            vec![ev("docker-compose.yml", 3)],
        ),
        relation(
            &api(),
            &stripe(),
            RelationKind::Calls,
            vec![ev("services/api/src/server.test.ts", 3)],
        ),
        relation(&user(), &api(), RelationKind::Uses, vec![ev(CHECKOUT, 10)]),
        relation(
            &api(),
            &db(),
            RelationKind::DependsOn,
            vec![ev(CHECKOUT, 10)],
        ),
    ];
    assert_eq!(cited(&model), []);
}

#[test]
fn every_window_relation_kind_gives_windows_and_the_calling_container_is_the_container_end() {
    for kind in WINDOW_RELATIONS {
        let mut model = shop_model();
        model.containers.retain(|c| c.id == db());
        model.relations = vec![relation(&api(), &stripe(), kind, vec![ev(CHECKOUT, 5)])];
        assert_eq!(cited(&model).len(), 1, "{kind:?}");
    }
    // A webhook from an external system belongs to the container it calls.
    let mut model = shop_model();
    model.containers.retain(|c| c.id == db());
    model.relations = vec![relation(
        &stripe(),
        &api(),
        RelationKind::Webhook,
        vec![ev(WEBHOOKS, 9)],
    )];
    assert_eq!(cited(&model)[0].container, api());
    // A relation between two non-containers gives none.
    model.relations = vec![relation(
        &user(),
        &stripe(),
        RelationKind::Calls,
        vec![ev(WEBHOOKS, 9)],
    )];
    assert_eq!(cited(&model), []);
    assert_eq!(calling_container(&api(), &stripe()), Some(&api()));
    let (s, a) = (stripe(), api());
    assert_eq!(calling_container(&s, &a), Some(&a));
    assert_eq!(calling_container(&user(), &stripe()), None);
}

#[test]
fn only_files_the_detectors_read_as_source_are_sources() {
    for path in [
        "src/main.rs",
        "services/api/src/routes/a.ts",
        "app/views.py",
        "cmd/server/main.go",
    ] {
        assert!(is_source(path), "{path}");
    }
    for path in [
        "package.json",
        "Cargo.toml",
        ".github/workflows/ci.yml",
        "docker-compose.yml",
        ".env",
        "README.md",
        "node_modules/x/index.js",
        "src/a.test.ts",
    ] {
        assert!(!is_source(path), "{path}");
    }
}
