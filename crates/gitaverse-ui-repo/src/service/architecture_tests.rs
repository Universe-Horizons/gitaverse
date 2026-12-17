//! The mapping of the core's architecture records to the view model's.

use gitaverse_application::architecture as core;
use std::sync::Arc;

use gitaverse_ui_model::architecture::{
    ArchExportChanges, ArchExportRequest, ArchModel, ArchPhase, ExportChange, ExportChoice,
    ExportSections, SavedFile,
};

use super::architecture::{
    ages_of, baselines_of, change_of, choice_of, choice_to_core, commit_of, discovery_of,
    excerpt_of, export_file_of, export_params, ms_of, phase_of, plan_of, removals_of,
    saved_file_of, summary_of,
};

#[test]
fn every_phase_maps_to_its_own() {
    assert_eq!(phase_of(core::Phase::Listing), ArchPhase::Listing);
    assert_eq!(phase_of(core::Phase::Reading), ArchPhase::Reading);
    assert_eq!(phase_of(core::Phase::Assembling), ArchPhase::Assembling);
}

#[test]
fn every_saved_file_maps_to_its_own() {
    assert_eq!(saved_file_of(core::SavedFile::Missing), SavedFile::Missing);
    assert_eq!(saved_file_of(core::SavedFile::Present), SavedFile::Present);
    assert_eq!(saved_file_of(core::SavedFile::Newer), SavedFile::Newer);
    assert_eq!(saved_file_of(core::SavedFile::Invalid), SavedFile::Invalid);
}

#[test]
fn every_export_change_maps_to_its_own() {
    let pairs = [
        (core::ExportChange::NewFile, ExportChange::NewFile),
        (core::ExportChange::RegionAdded, ExportChange::RegionAdded),
        (
            core::ExportChange::RegionReplaced,
            ExportChange::RegionReplaced,
        ),
        (core::ExportChange::LinkAdded, ExportChange::LinkAdded),
        (core::ExportChange::LinkReplaced, ExportChange::LinkReplaced),
        (core::ExportChange::Unchanged, ExportChange::Unchanged),
    ];
    for (from, to) in pairs {
        assert_eq!(change_of(from), to);
    }
}

#[test]
fn an_export_request_keeps_its_section_of_what_changed() {
    let mut model = ArchModel::default();
    model.system.name = "shop".into();
    let mut base = model.clone();
    base.system.name = "old shop".into();
    let request = ArchExportRequest {
        choice: Some(ExportChoice::Docs),
        sections: ExportSections {
            flows: false,
            ..ExportSections::default()
        },
        changes: Some(ArchExportChanges {
            since: "a1b2c3d, 9 Nov 2026".to_owned(),
            base: Arc::new(base.clone()),
        }),
    };
    let p = export_params("/repo".to_owned(), &model, &request);
    assert_eq!(p.root, "/repo");
    assert_eq!(p.model, model);
    assert_eq!(p.choice, Some(core::ExportChoice::Docs));
    assert_eq!(p.sections, request.sections);
    let changes = p.changes.unwrap();
    assert_eq!(changes.since, "a1b2c3d, 9 Nov 2026");
    assert_eq!(changes.base, base);
    let without = ArchExportRequest {
        changes: None,
        ..request
    };
    assert_eq!(
        export_params("/repo".to_owned(), &model, &without).changes,
        None
    );
}

#[test]
fn each_export_choice_maps_in_both_directions() {
    let pairs = [
        (core::ExportChoice::Readme, ExportChoice::Readme),
        (core::ExportChoice::Docs, ExportChoice::Docs),
        (
            core::ExportChoice::Other("notes/arch.md".to_owned()),
            ExportChoice::Other("notes/arch.md".to_owned()),
        ),
    ];
    for (c, v) in pairs {
        assert_eq!(choice_of(c.clone()), v);
        assert_eq!(choice_to_core(&v), c);
    }
}

#[test]
fn a_plan_keeps_its_files_text_and_recommendation() {
    let plan = plan_of(core::ExportPlan {
        files: vec![core::ExportFile {
            path: "docs/architecture.md".to_owned(),
            exists: false,
            change: core::ExportChange::NewFile,
            lines: 40,
            region_lines: 38,
        }],
        preview: "# Architecture\n".to_owned(),
        recommended: core::ExportChoice::Docs,
        readme_lines: Some(12),
    });
    assert_eq!(plan.files.len(), 1);
    assert_eq!(&*plan.preview, "# Architecture\n");
    assert_eq!(plan.recommended, ExportChoice::Docs);
    assert_eq!(plan.readme_lines, Some(12));
    let file = export_file_of(core::ExportFile {
        path: "README.md".to_owned(),
        exists: true,
        change: core::ExportChange::LinkAdded,
        lines: 13,
        region_lines: 1,
    });
    assert_eq!(file.path, "README.md");
    assert!(file.exists);
    assert_eq!(file.change, ExportChange::LinkAdded);
    assert_eq!((file.lines, file.region_lines), (13, 1));
}

#[test]
fn an_excerpt_keeps_every_field() {
    let e = excerpt_of(core::Excerpt {
        path: "a/b.txt".to_owned(),
        first_line: 3,
        lines: vec!["x".to_owned(), "y".to_owned()],
        cited_start: 4,
        cited_lines: 1,
        masked: true,
    });
    assert_eq!(e.path, "a/b.txt");
    assert_eq!((e.first_line, e.cited_start, e.cited_lines), (3, 4, 1));
    assert_eq!(e.lines, ["x", "y"]);
    assert!(e.masked);
}

#[test]
fn a_discovery_without_a_saved_document_has_none() {
    let model: ArchModel = gitaverse_ui_model::architecture::demo_model();
    let d = discovery_of(core::Discovered {
        model: model.clone(),
        saved: core::SavedFile::Missing,
        saved_document: None,
    });
    assert_eq!(*d.model, model);
    assert_eq!(d.saved, SavedFile::Missing);
    assert!(d.saved_document.is_none());
}

fn rev(oid: &str, time: i64) -> core::RevInfo {
    core::RevInfo {
        oid: oid.to_owned(),
        time,
        summary: format!("subject of {oid}"),
    }
}

#[test]
fn seconds_become_milliseconds() {
    assert_eq!(ms_of(1_700_000_000), 1_700_000_000_000);
    assert_eq!(ms_of(i64::MAX), i64::MAX);
    let c = commit_of(rev("abc", 12));
    assert_eq!((c.oid.as_str(), c.time_ms), ("abc", 12_000));
    assert_eq!(c.summary, "subject of abc");
}

#[test]
fn the_baselines_keep_their_counts_days_and_tag_names_with_times_in_milliseconds() {
    use gitaverse_api_architecture::{
        ArchitectureBaselineRevisions, ArchitectureCommitsAgo, ArchitectureDaysAgo, ArchitectureTag,
    };
    let b = baselines_of(ArchitectureBaselineRevisions {
        head: Some(rev("h", 100)),
        commits_ago: vec![ArchitectureCommitsAgo {
            commits: 10,
            oid: "c10".into(),
            time: 90,
            summary: "s".into(),
        }],
        days_ago: vec![ArchitectureDaysAgo {
            days: 30,
            oid: "d30".into(),
            time: 80,
            summary: "s".into(),
        }],
        tags: vec![ArchitectureTag {
            name: "v2".into(),
            oid: "t2".into(),
            time: 70,
            summary: "s".into(),
        }],
    });
    assert_eq!(b.head.map(|h| h.time_ms), Some(100_000));
    assert_eq!(b.commits_ago.get(&10).map(|c| c.time_ms), Some(90_000));
    assert_eq!(b.days_ago.get(&30).map(|c| c.oid.as_str()), Some("d30"));
    assert_eq!(b.tags.len(), 1);
    assert_eq!(b.tags[0].name, "v2");
    assert_eq!(b.tags[0].commit.time_ms, 70_000);
}

#[test]
fn an_age_carries_both_commits_in_milliseconds_and_whether_it_is_exact() {
    let mut parts = std::collections::BTreeMap::new();
    parts.insert(
        gitaverse_application::architecture::model::ElementId::container(
            "services/worker",
            "worker",
        ),
        core::FirstSeen {
            by: rev("by", 50),
            after: Some(rev("after", 40)),
            exact: true,
        },
    );
    parts.insert(
        gitaverse_application::architecture::model::ElementId::container("", "root"),
        core::FirstSeen {
            by: rev("root", 5),
            after: None,
            exact: false,
        },
    );
    let ages = ages_of(core::Ages {
        head: "h".into(),
        window_days: 90,
        parts,
        probes: 3,
        cut: true,
    });
    assert!(ages.cut);
    assert_eq!(ages.head, "h");
    let w = ages.parts.values().find(|f| f.by_oid == "by").unwrap();
    assert_eq!((w.by_ms, w.after_ms, w.exact), (50_000, Some(40_000), true));
    assert_eq!(w.after_oid.as_deref(), Some("after"));
    let r = ages.parts.values().find(|f| f.by_oid == "root").unwrap();
    assert_eq!(
        (r.after_oid.clone(), r.after_ms, r.exact),
        (None, None, false)
    );
}

#[test]
fn a_summary_passes_its_names_caches_only_and_drift_on_as_they_are() {
    use gitaverse_ui_model::architecture::{ArchDrift, ArchSource};
    let s = summary_of(core::RootSummary {
        root: "/r".into(),
        source: core::SummarySource::Saved,
        services: vec!["api".into(), "worker".into()],
        data_stores: vec!["Redis".into()],
        caches_only: true,
        externals: vec!["Stripe".into()],
        counts: gitaverse_application::architecture::model::ArchSummary::default(),
        drift: Some(core::Drift {
            added: 2,
            removed: 1,
        }),
    });
    assert_eq!(s.source, ArchSource::Saved);
    assert_eq!(s.services, ["api", "worker"]);
    assert_eq!(s.data_stores, ["Redis"]);
    assert_eq!(s.externals, ["Stripe"]);
    assert!(s.caches_only);
    assert_eq!(
        s.drift,
        Some(ArchDrift {
            added: 2,
            removed: 1
        })
    );
}

#[test]
fn removals_name_the_commit_that_removed_each_part_with_its_first_line() {
    use gitaverse_application::architecture::model::ElementId;
    let rev = |oid: &str, summary: &str| core::RevInfo {
        oid: oid.to_owned(),
        time: 7,
        summary: summary.to_owned(),
    };
    let mailer = ElementId::container("services/mailer", "mailer");
    let queue = ElementId::container("compose", "queue");
    let mut parts = std::collections::BTreeMap::new();
    parts.insert(
        mailer.clone(),
        core::RemovedBy {
            by: rev("4b1dd0e", "drop the mailer"),
            last: rev("1a2b3c4", "send the receipts"),
            exact: true,
        },
    );
    parts.insert(
        queue.clone(),
        core::RemovedBy {
            by: rev("cccc", "later"),
            last: rev("aaaa", "earlier"),
            exact: false,
        },
    );
    let r = removals_of(core::Removals {
        head: "head".into(),
        base: "base".into(),
        parts,
    });
    assert_eq!(r.base, "base");
    let m = &r.parts[&mailer];
    assert_eq!(
        (
            m.by_oid.as_str(),
            m.by_summary.as_str(),
            m.last_oid.as_str(),
            m.exact
        ),
        ("4b1dd0e", "drop the mailer", "1a2b3c4", true)
    );
    let q = &r.parts[&queue];
    assert_eq!(
        (q.by_oid.as_str(), q.last_oid.as_str(), q.exact),
        ("cccc", "aaaa", false)
    );
}
