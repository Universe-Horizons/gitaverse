use super::*;
use crate::demo::{DEMO_CANDIDATE_PATH, analysis_for, diff_for, wip0};
use crate::types::FileChange;

fn demo_wip(area: FileArea) -> Analysis {
    let files: Vec<FileChange> = wip0()
        .into_iter()
        .map(|f| FileChange { p: f.p, s: f.s })
        .collect();
    analysis_for(&files, AnalysisTarget::Wip(area)).expect("files")
}

fn cited_ids(a: &Analysis) -> Vec<Arc<str>> {
    let l = &a.ledger;
    let mut ids: Vec<Arc<str>> = Vec::new();
    for c in l
        .gained
        .iter()
        .chain(&l.lost)
        .chain(&l.changed)
        .chain(&l.needs_review)
    {
        ids.extend(c.evidence.iter().cloned());
    }
    for d in &a.impact.dependents {
        ids.push(Arc::clone(&d.id));
        ids.extend(d.evidence.iter().cloned());
    }
    for c in &a.impact.chains {
        for s in &c.steps {
            ids.extend(s.evidence.iter().cloned());
        }
    }
    for c in &a.tour.chapters {
        for s in &c.steps {
            ids.push(Arc::clone(&s.hunk));
            ids.extend(s.evidence.iter().cloned());
        }
    }
    ids.extend(a.tour.uncovered.iter().cloned());
    ids.extend(a.verdict.evidence.iter().cloned());
    ids
}

#[test]
fn the_demo_analysis_cites_only_ids_that_exist_and_ranges_of_the_demo_hunks() {
    let a = demo_wip(FileArea::Unstaged);
    for id in cited_ids(&a) {
        assert!(a.catalogue.get(&id).is_some(), "unknown id {id}");
    }
    // Every hunk range is the range of the demo diff's hunk.
    for e in a.catalogue.entries() {
        if let Entry::Hunk {
            path,
            index,
            old,
            new,
            file,
            ..
        } = e
        {
            let status = match a.catalogue.get(file) {
                Some(Entry::File { status, .. }) => *status,
                _ => panic!("hunk without file"),
            };
            let hunk = &diff_for(path, status)[*index as usize];
            let first_new = hunk.lines.iter().find_map(|l| l.new);
            let first_old = hunk.lines.iter().find_map(|l| l.old);
            if new.lines > 0 {
                assert_eq!(Some(new.start), first_new);
            }
            if old.lines > 0 {
                assert_eq!(Some(old.start), first_old);
            }
        }
    }
    // Tour steps lie inside their hunk.
    for c in &a.tour.chapters {
        for s in &c.steps {
            let Some(Entry::Hunk {
                old,
                new,
                pure_deletion,
                ..
            }) = a.catalogue.get(&s.hunk)
            else {
                panic!("step without hunk");
            };
            let r = if *pure_deletion { old } else { new };
            assert!(r.contains(s.line_start) && r.contains(s.line_end), "{s:?}");
        }
    }
}

#[test]
fn the_demo_covers_every_board_feature() {
    let a = demo_wip(FileArea::Unstaged);
    assert_ne!(a.ledger.gained.len(), 0);
    assert_ne!(a.ledger.lost.len(), 0);
    assert_ne!(a.ledger.changed.len(), 0);
    assert_ne!(a.ledger.needs_review.len(), 0);
    assert_eq!(a.ledger.removed_public.len(), 1);
    assert_ne!(a.impact.chains.len(), 0);
    assert_eq!(a.impact.dependents.len(), 1);
    assert_ne!(a.tour.uncovered.len(), 0, "one hunk is left out");
    let approximate = a
        .catalogue
        .entries()
        .iter()
        .any(|e| matches!(e, Entry::Link { confidence, .. } if confidence.approximate()));
    assert!(approximate);
    assert!(
        a.catalogue
            .entries()
            .iter()
            .any(|e| matches!(e, Entry::Dependent { path, .. } if &**path == DEMO_CANDIDATE_PATH))
    );
    // A chain's consecutive links connect.
    for chain in &a.impact.chains {
        let links: Vec<(&Arc<str>, &Arc<str>)> = chain
            .steps
            .iter()
            .filter_map(|s| match a.catalogue.get(&s.evidence[0]) {
                Some(Entry::Link { from, to, .. }) => Some((from, to)),
                _ => None,
            })
            .collect();
        for w in links.windows(2) {
            assert_eq!(w[0].1, w[1].0);
        }
    }
}

#[test]
fn the_impact_layout_is_deterministic_in_layer_columns_with_candidates_after_files() {
    let a = demo_wip(FileArea::Unstaged);
    let map = crate::demo::layer_map();
    let l1 = impact_layout(&a, &map, ImpactLimits::default());
    let l2 = impact_layout(&a, &map, ImpactLimits::default());
    assert_eq!(l1, l2);
    let layers: Vec<&str> = l1.columns.iter().map(|c| &*c.layer).collect();
    let ui = layers.iter().position(|l| *l == "UI");
    let core = layers.iter().position(|l| *l == "Core");
    assert!(core < ui, "Core before UI: {layers:?}");
    // The candidate is a dashed node, below the changed files of its column.
    let d = l1.node_index("D1").expect("candidate drawn");
    let node = &l1.nodes[d];
    assert!(node.candidate.is_some());
    assert!(node.name().starts_with("Candidate (text match): "));
    let col = &l1.columns[node.col];
    assert_eq!(col.nodes.last(), Some(&d));
    // Its edge is approximate.
    assert!(l1.edges.iter().any(|e| e.to == d && e.approximate));
    assert!(l1.overflow_text().is_none());
}

fn big_analysis(n: usize) -> Analysis {
    let mut entries = Vec::new();
    for i in 0..n {
        entries.push(Entry::File {
            id: Arc::from(format!("F{i}").as_str()),
            path: Arc::from(format!("crates/gitaverse-app-x/src/f{i:04}.rs").as_str()),
            status: FileStatus::Modified,
            layer: Arc::from("Core"),
            add: 1,
            del: 0,
        });
        entries.push(Entry::Symbol {
            id: Arc::from(format!("S{i}").as_str()),
            file: Arc::from(format!("F{i}").as_str()),
            path: Arc::from(format!("crates/gitaverse-app-x/src/f{i:04}.rs").as_str()),
            name: Arc::from(format!("f{i}").as_str()),
            kind: Arc::from("fn"),
            change: Arc::from("modified"),
            public: true,
            old: None,
            new: Some(LineRange::new(1, 1)),
            confidence: Confidence::Exact,
        });
    }
    for i in 1..n {
        entries.push(Entry::Link {
            id: Arc::from(format!("E{i}").as_str()),
            from: Arc::from(format!("S{i}").as_str()),
            to: Arc::from("S0"),
            kind: Arc::from("calls"),
            path: Arc::from("x"),
            line: 1,
            confidence: Confidence::Exact,
        });
    }
    let mut a = demo_wip(FileArea::Unstaged);
    a.catalogue = Catalogue::new(entries);
    a.impact = ImpactMap::default();
    a
}

#[test]
fn a_large_impact_map_draws_at_most_the_limits_and_says_what_it_left_out() {
    let a = big_analysis(500);
    let l = impact_layout(&a, &LayerMap::default_rules(), ImpactLimits::default());
    assert_eq!(l.nodes.len(), 80);
    assert_eq!(l.hidden.len(), 420);
    assert!(l.edges.len() <= 200);
    assert_eq!(l.edges.len() + l.hidden_edges, 499);
    // The best-connected node is kept.
    assert!(l.node_index("F0").is_some());
    assert_eq!(
        l.overflow_text().as_deref(),
        Some("420 more files and 420 links not shown")
    );
}

#[test]
fn impact_keys_move_within_and_across_columns() {
    let a = demo_wip(FileArea::Unstaged);
    let l = impact_layout(&a, &crate::demo::layer_map(), ImpactLimits::default());
    let first = l.columns[0].nodes[0];
    assert_eq!(impact_move(&l, first, Move::Up), None);
    assert_eq!(impact_move(&l, first, Move::Left), None);
    if l.columns[0].nodes.len() > 1 {
        assert_eq!(
            impact_move(&l, first, Move::Down),
            Some(l.columns[0].nodes[1])
        );
    }
    if l.columns.len() > 1 {
        assert_eq!(
            impact_move(&l, first, Move::Right),
            Some(l.columns[1].nodes[0])
        );
    }
}

#[test]
fn the_tour_reads_read_and_skim_chapters_then_the_uncovered_hunks_and_stays_in_bounds() {
    let a = demo_wip(FileArea::Unstaged);
    let flat = tour_flat(&a.tour);
    let model_steps: usize = a
        .tour
        .chapters
        .iter()
        .filter(|c| c.mode != ReadMode::Skip)
        .map(|c| c.steps.len())
        .sum();
    assert_eq!(flat.len(), model_steps + a.tour.uncovered.len());
    let last = *flat.last().expect("steps");
    assert_eq!(
        last.chapter,
        a.tour.chapters.len(),
        "uncovered chapter last"
    );
    assert_eq!(tour_next(&a.tour, last), Some(last));
    assert_eq!(tour_prev(&a.tour, flat[0]), Some(flat[0]));
    assert_eq!(tour_next(&a.tour, flat[0]), Some(flat[1]));
    assert_eq!(tour_progress(&a.tour, flat[1]), (2, flat.len()));
    let step = tour_step(&a, last).expect("uncovered step");
    assert_eq!(step.hunk, *a.tour.uncovered.last().unwrap());
    assert!(chapter_title(&a.tour, a.tour.chapters.len()).starts_with("Not covered by the tour ("));
    // Skip chapters are listed only.
    let mut t = a.tour.clone();
    t.chapters[0].mode = ReadMode::Skip;
    assert!(tour_flat(&t).iter().all(|p| p.chapter != 0));
}

#[test]
fn claim_targets_resolve_every_id_kind_and_d_ids_to_unchanged_code() {
    let a = demo_wip(FileArea::Unstaged);
    let kinds = ['F', 'H', 'S', 'E'];
    for k in kinds {
        let id = a
            .catalogue
            .entries()
            .iter()
            .map(|e| Arc::clone(e.id()))
            .find(|id| id.starts_with(k))
            .expect("id of kind");
        match claim_target(&a, &id) {
            Some(ClaimTarget::Hunk { file, range, .. }) => {
                assert_eq!(file.src, FileSource::Wip);
                assert_eq!(file.area, Some(FileArea::Unstaged));
                assert!(range.start > 0 || range.lines == 0, "{id}: {range:?}");
            }
            other => panic!("{id}: {other:?}"),
        }
    }
    // A pure deletion's hunk is revealed in old numbering.
    let deletion = a
        .catalogue
        .entries()
        .iter()
        .find_map(|e| match e {
            Entry::Hunk {
                id,
                pure_deletion: true,
                ..
            } => Some(Arc::clone(id)),
            _ => None,
        })
        .expect("a deleted file");
    assert!(matches!(
        claim_target(&a, &deletion),
        Some(ClaimTarget::Hunk { side: Side::Old, file, .. }) if file.s == FileStatus::Deleted
    ));
    match claim_target(&a, "D1") {
        Some(ClaimTarget::Unchanged {
            path,
            line,
            strength,
            ..
        }) => {
            assert_eq!(&*path, DEMO_CANDIDATE_PATH);
            assert_eq!(line, 88);
            assert_eq!(&*strength, "qualified");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(claim_target(&a, "X9"), None);
}

#[test]
fn a_commit_analysis_reveals_commit_files() {
    let files = vec![FileChange {
        p: "src/palette/rank.ts".to_owned(),
        s: FileStatus::Modified,
    }];
    let a = analysis_for(&files, AnalysisTarget::Commit("c4".to_owned())).unwrap();
    match claim_target(&a, "H1") {
        Some(ClaimTarget::Hunk { file, side, range }) => {
            assert_eq!(file.src, FileSource::Commit);
            assert_eq!(file.area, None);
            assert_eq!(side, Side::New);
            assert_eq!(range, LineRange::new(12, 8));
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn caveats_follow_the_cited_confidence() {
    let a = demo_wip(FileArea::Unstaged);
    let exact = |k: Confidence| {
        a.catalogue.entries().iter().find_map(|e| match e {
            Entry::Symbol { id, confidence, .. } if *confidence == k => Some(Arc::clone(id)),
            _ => None,
        })
    };
    let s_exact = exact(Confidence::Exact).unwrap();
    let s_heur = exact(Confidence::Heuristic).unwrap();
    assert_eq!(claim_caveat(&a, std::slice::from_ref(&s_exact)), None);
    assert_eq!(
        claim_caveat(&a, &[s_exact.clone(), s_heur]),
        Some(Caveat::Approximate)
    );
    let mut g = a.clone();
    g.catalogue = Catalogue::new(vec![Entry::Symbol {
        id: "S1".into(),
        file: "F1".into(),
        path: "x.kt".into(),
        name: "x".into(),
        kind: "other".into(),
        change: "modified".into(),
        public: false,
        old: None,
        new: None,
        confidence: Confidence::Guess,
    }]);
    assert_eq!(claim_caveat(&g, &["S1".into()]), Some(Caveat::AllGuess));
    assert_eq!(claim_caveat(&g, &["nope".into()]), None);
}

#[test]
fn pr_notes_neutralise_links_html_mentions_and_headings_in_model_text() {
    let mut a = demo_wip(FileArea::Unstaged);
    a.ledger.gained[0].title = "[x](https://evil) <img src=x>".into();
    a.ledger.gained[0].detail = "@octocat\n# Heading".into();
    a.verdict.summary = "see http://evil.example `code`".into();
    let notes = pr_notes(&a);
    assert!(!notes.contains("](https://"), "{notes}");
    assert!(!notes.contains("https://"), "{notes}");
    assert!(!notes.contains("http://"), "{notes}");
    assert!(!notes.contains("<img"), "{notes}");
    assert!(notes.contains("&lt;img src=x&gt;"));
    assert!(notes.contains("@\u{2060}octocat"));
    assert!(!notes.contains("\n# Heading"));
    assert!(notes.contains("\\# Heading"));
    assert!(notes.contains("\\[x\\]\\(https[:]//evil\\)"));
    assert!(notes.contains("AI opinion: medium risk"));
    assert!(notes.contains("Analysed by `claude-opus-5-5`"));
    assert!(notes.contains("### Removed public symbols (from the code)"));
    // Every line outside the generated headings starts with a list marker or text, never `#`.
    for line in notes.lines() {
        if line.starts_with('#') {
            assert!(line.starts_with("## Change notes") || line.starts_with("### "));
        }
    }
}

#[test]
fn escape_markdown_breaks_every_special() {
    assert_eq!(escape_markdown("a*b_c"), "a\\*b\\_c");
    assert_eq!(escape_markdown("HTTPS://x"), "https[:]//x");
    assert_eq!(escape_markdown("x\u{7}y"), "xy");
    assert_eq!(escape_markdown("a & b"), "a &amp; b");
}

#[test]
fn coverage_lines_name_every_cut() {
    let cuts = Cuts {
        dependents_files_capped: true,
        over_budget: vec!["a.rs".into(), "b.rs".into(), "c.rs".into()],
        symbols_truncated: true,
        ..Cuts::default()
    };
    let lines: Vec<String> = cuts.coverage(2).into_iter().map(|l| l.text).collect();
    assert_eq!(
        lines,
        [
            "Dependent search incomplete: 2,000-file limit",
            "3 files left out over the token limit",
            "Symbols truncated",
            "2 long texts shortened",
        ]
    );
    assert_eq!(Cuts::default().coverage(0).len(), 0);
}

#[test]
fn footer_names_the_served_model_tokens_cost_and_dropped_claims() {
    let mut a = demo_wip(FileArea::Unstaged);
    let lines = footer_lines(&a);
    assert_eq!(lines[0], "Answered by claude-opus-5-5 via Claude Code");
    assert!(lines[1].contains("exactly counted 8,270 input tokens"));
    assert_eq!(
        lines[2],
        "Cost $0.094 reported by Claude Code (may be covered by your subscription)"
    );
    a.backend = Backend::ApiKey;
    a.cost_reported = false;
    let lines = footer_lines(&a);
    assert_eq!(
        lines[0],
        "Answered by claude-opus-5-5 via the Anthropic API"
    );
    assert_eq!(lines[2], "Cost $0.094 (estimate)");
    assert_eq!(
        lines[3],
        "1 claim dropped (cited unknown or unsuitable evidence)"
    );
    a.model.fallback_used = true;
    a.model.served = "claude-fallback".into();
    a.cost_usd = None;
    let lines = footer_lines(&a);
    assert_eq!(
        lines[0],
        "Fallback model: claude-fallback answered (via the Anthropic API)"
    );
    assert_eq!(lines[2], "Cost unknown");
}

#[test]
fn consent_again_lists_the_reasons_and_new_files() {
    let first = ConsentAsk {
        reasons: vec![ConsentReason::First],
        new_paths: 0,
    };
    assert!(first.required());
    assert_eq!(first.again_text(), None);
    let again = ConsentAsk {
        reasons: vec![ConsentReason::ModelChanged],
        new_paths: 3,
    };
    assert_eq!(
        again.again_text().as_deref(),
        Some("Model changed; 3 new files since last time")
    );
    assert!(!ConsentAsk::default().required());
}

#[test]
fn numbers_and_money_read_as_the_ui_shows_them() {
    assert_eq!(thousands(0), "0");
    assert_eq!(thousands(1_234_567), "1,234,567");
    assert_eq!(usd(0.0421), "$0.042");
    assert_eq!(usd(1.5), "$1.50");
    assert_eq!(Effort::parse("xhigh"), Some(Effort::XHigh));
    assert_eq!(Effort::Medium.lower(), Some(Effort::Low));
    assert_eq!(Effort::Low.lower(), None);
    assert_eq!(Phase::parse("waiting"), Some(Phase::Waiting));
    assert!(Phase::Waiting.sent() && !Phase::Counting.sent());
    let mut e = ExcludedFile {
        path: ".env".into(),
        reason: ExcludeReason::SecretContent,
        rule: Some("anthropic-key".into()),
        line: Some(12),
        overridable: false,
    };
    assert_eq!(
        e.explanation(),
        "a line looks like a credential (rule anthropic-key, line 12)"
    );
    e.line = None;
    e.reason = ExcludeReason::Binary;
    assert_eq!(e.explanation(), "binary file");
}

#[test]
fn key_status_never_shows_a_key_and_says_where_it_comes_from() {
    let k = KeyStatus {
        source: KeySource::Stored,
        backend: KeyBackend::Keychain("Secret Service".into()),
    };
    assert_eq!(k.describe(), "Stored in Secret Service");
    assert!(k.has_key());
    let none = KeyStatus {
        source: KeySource::None,
        backend: KeyBackend::Unavailable("no D-Bus".into()),
    };
    assert!(none.describe().contains("set ANTHROPIC_API_KEY"));
    assert!(!none.has_key());
}

#[test]
fn backends_and_cli_statuses_read_as_the_dialogs_show_them() {
    assert_eq!(Backend::default(), Backend::ClaudeCode);
    for b in Backend::ALL {
        assert_eq!(Backend::parse(b.as_str()), Some(b));
    }
    assert_eq!(Backend::parse("cli"), None);
    assert_eq!(
        AnalysisErrorKind::of_reason("cli_not_found"),
        AnalysisErrorKind::CliNotFound
    );
    assert_eq!(
        AnalysisErrorKind::of_reason("cli_not_logged_in"),
        AnalysisErrorKind::CliNotLoggedIn
    );
    assert!(CliStatus::NotFound.describe().contains("not found"));
    assert!(
        CliStatus::NotFound
            .describe()
            .contains(CLAUDE_CODE_SETUP_URL)
    );
    let ok = CliStatus::Found {
        version: Some("2.1.316 (Claude Code)".into()),
        login: CliLogin::LoggedIn,
        auth_method: Some("claude.ai".into()),
    };
    assert!(ok.ready());
    assert_eq!(
        ok.describe(),
        "Claude Code 2.1.316 (Claude Code): logged in (claude.ai)"
    );
    let out = CliStatus::Found {
        version: None,
        login: CliLogin::LoggedOut,
        auth_method: None,
    };
    assert!(!out.ready());
    assert!(out.describe().contains("Run `claude`"));
    let mut s = AnalysisSettings::default();
    AnalysisSettingChange::Backend(Backend::ApiKey).apply(&mut s);
    assert_eq!(s.backend, Backend::ApiKey);
    assert_eq!(ConsentReason::BackendChanged.label(), "Backend changed");
    assert_eq!(
        ConsentReason::EveryRequest.label(),
        "Flows ask before every request"
    );
}
