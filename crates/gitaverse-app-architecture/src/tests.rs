//! The records that cross the API: each serialises to the JSON the API group serves (compared
//! with a `json!` value, so this test fixes the wire) and reads back equal.

use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

use super::*;

fn crosses_the_api<T: Serialize + DeserializeOwned>() {}

/// `value` serialises to `expected` and reads back equal.
fn wire<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(
    value: &T,
    expected: &Value,
) {
    let actual = serde_json::to_value(value).unwrap();
    assert_eq!(&actual, expected);
    let back: T = serde_json::from_value(actual).unwrap();
    assert_eq!(&back, value);
}

#[test]
fn the_records_of_the_api_serialise_and_deserialise() {
    crosses_the_api::<Phase>();
    crosses_the_api::<SavedFile>();
    crosses_the_api::<Discovered>();
    crosses_the_api::<ExportChoice>();
    crosses_the_api::<ExportChange>();
    crosses_the_api::<ExportFile>();
    crosses_the_api::<ExportPlan>();
    crosses_the_api::<Excerpt>();
    crosses_the_api::<DiscoveredAt>();
    crosses_the_api::<RevInfo>();
    crosses_the_api::<Ages>();
    crosses_the_api::<FirstSeen>();
    crosses_the_api::<Removals>();
    crosses_the_api::<RemovedBy>();
    crosses_the_api::<RootSummary>();
    crosses_the_api::<SummarySource>();
    crosses_the_api::<Drift>();
}

#[test]
fn the_saved_model_lives_in_the_gitaverse_folder() {
    assert_eq!(SAVED_PATH, ".gitaverse/architecture.json");
}

#[test]
fn an_export_request_has_every_section_by_default() {
    let request = ExportRequest::default();
    assert_eq!(request.choice, None);
    assert_eq!(request.sections, model::ExportSections::default());
}

#[test]
fn the_three_phases_are_words() {
    wire(&Phase::Listing, &json!("listing"));
    wire(&Phase::Reading, &json!("reading"));
    wire(&Phase::Assembling, &json!("assembling"));
}

#[test]
fn a_discovery_carries_the_state_of_the_saved_file_in_each_of_its_four_states() {
    let mut m = model::ArchModel::default();
    m.system.name = "shop".into();
    let document = model::ArchDocument::new(m.clone());
    let model_json = serde_json::to_value(&m).unwrap();
    let document_json = serde_json::to_value(&document).unwrap();
    for (saved, word) in [
        (SavedFile::Missing, "missing"),
        (SavedFile::Newer, "newer"),
        (SavedFile::Invalid, "invalid"),
    ] {
        wire(
            &Discovered {
                model: m.clone(),
                saved,
                saved_document: None,
            },
            &json!({ "model": model_json, "saved": word, "savedDocument": null }),
        );
    }
    wire(
        &Discovered {
            model: m,
            saved: SavedFile::Present,
            saved_document: Some(document),
        },
        &json!({ "model": model_json, "saved": "present", "savedDocument": document_json }),
    );
}

#[test]
fn an_export_plan_names_every_kind_of_change_and_its_numbers() {
    let changes = [
        (ExportChange::NewFile, "newFile"),
        (ExportChange::RegionAdded, "regionAdded"),
        (ExportChange::RegionReplaced, "regionReplaced"),
        (ExportChange::LinkAdded, "linkAdded"),
        (ExportChange::LinkReplaced, "linkReplaced"),
        (ExportChange::Unchanged, "unchanged"),
    ];
    let plan = ExportPlan {
        files: changes
            .iter()
            .zip(1_u32..)
            .map(|((change, _), n)| ExportFile {
                path: format!("docs/f{n}.md"),
                exists: n % 2 == 0,
                change: *change,
                lines: n * 10,
                region_lines: n,
            })
            .collect(),
        preview: "<!-- region -->\n".to_owned(),
        recommended: ExportChoice::Docs,
        readme_lines: Some(12),
    };
    let files: Vec<Value> = changes
        .iter()
        .zip(1_u32..)
        .map(|((_, word), n)| {
            json!({
                "path": format!("docs/f{n}.md"),
                "exists": n % 2 == 0,
                "change": word,
                "lines": n * 10,
                "regionLines": n,
            })
        })
        .collect();
    wire(
        &plan,
        &json!({
            "files": files,
            "preview": "<!-- region -->\n",
            "recommended": { "kind": "docs" },
            "readmeLines": 12,
        }),
    );
    wire(
        &ExportPlan {
            files: Vec::new(),
            preview: String::new(),
            recommended: ExportChoice::Readme,
            readme_lines: None,
        },
        &json!({ "files": [], "preview": "", "recommended": { "kind": "readme" }, "readmeLines": null }),
    );
}

#[test]
fn each_export_choice_is_a_kind_with_a_path_for_a_custom_document() {
    wire(&ExportChoice::Readme, &json!({ "kind": "readme" }));
    wire(&ExportChoice::Docs, &json!({ "kind": "docs" }));
    wire(
        &ExportChoice::Other("docs/system.md".to_owned()),
        &json!({ "kind": "other", "path": "docs/system.md" }),
    );
}

#[test]
fn an_excerpt_names_its_first_and_cited_lines() {
    wire(
        &Excerpt {
            path: "services/api/.env".to_owned(),
            first_line: 2,
            lines: vec!["A=".to_owned(), "B=".to_owned()],
            cited_start: 3,
            cited_lines: 1,
            masked: true,
        },
        &json!({
            "path": "services/api/.env",
            "firstLine": 2,
            "lines": ["A=", "B="],
            "citedStart": 3,
            "citedLines": 1,
            "masked": true,
        }),
    );
}

fn rev(n: u8) -> RevInfo {
    RevInfo {
        oid: format!("{n:040}"),
        time: 1_700_000_000 + i64::from(n),
        summary: format!("Commit {n}"),
    }
}

#[test]
fn a_model_at_a_commit_names_the_commit_its_author_time_and_the_cache() {
    let mut m = model::ArchModel::default();
    m.system.name = "shop".into();
    let model_json = serde_json::to_value(&m).unwrap();
    wire(
        &DiscoveredAt {
            model: m,
            oid: "ab".repeat(20),
            time: 1_700_000_000,
            cached: true,
        },
        &json!({ "model": model_json, "oid": "ab".repeat(20), "time": 1_700_000_000, "cached": true }),
    );
}

#[test]
fn ages_name_each_part_by_its_id_with_an_optional_after() {
    let mut parts = std::collections::BTreeMap::new();
    parts.insert(
        model::ElementId::config_key("PORT"),
        FirstSeen {
            by: rev(2),
            after: Some(rev(1)),
            exact: true,
        },
    );
    parts.insert(
        model::ElementId::config_key("REDIS_URL"),
        FirstSeen {
            by: rev(1),
            after: None,
            exact: false,
        },
    );
    let ages = Ages {
        head: rev(3).oid,
        window_days: 90,
        parts,
        probes: 4,
        cut: false,
    };
    let r = |n: u8| serde_json::to_value(rev(n)).unwrap();
    assert_eq!(
        r(2),
        json!({ "oid": format!("{:040}", 2), "time": 1_700_000_002, "summary": "Commit 2" })
    );
    wire(
        &ages,
        &json!({
            "head": format!("{:040}", 3),
            "windowDays": 90,
            "parts": {
                "cfg:PORT": { "by": r(2), "after": r(1), "exact": true },
                "cfg:REDIS_URL": { "by": r(1), "exact": false },
            },
            "probes": 4,
            "cut": false,
        }),
    );
}

#[test]
fn removals_name_each_part_by_its_id_with_the_commit_that_removed_it_and_the_last_that_held_it() {
    let mut parts = std::collections::BTreeMap::new();
    parts.insert(
        model::ElementId::container("services/mailer", "mailer"),
        RemovedBy {
            by: rev(3),
            last: rev(2),
            exact: true,
        },
    );
    let removals = Removals {
        head: rev(3).oid,
        base: rev(1).oid,
        parts,
    };
    let r = |n: u8| serde_json::to_value(rev(n)).unwrap();
    wire(
        &removals,
        &json!({
            "head": format!("{:040}", 3),
            "base": format!("{:040}", 1),
            "parts": {
                "ctr:services/mailer#mailer": { "by": r(3), "last": r(2), "exact": true },
            },
        }),
    );
}

#[test]
fn a_summary_says_where_it_comes_from_and_its_drift_only_when_there_is_one() {
    for (source, word) in [
        (SummarySource::Saved, "saved"),
        (SummarySource::Quick, "quick"),
        (SummarySource::Nothing, "nothing"),
    ] {
        wire(&source, &json!(word));
    }
    let summary = RootSummary {
        root: "/work/shop".to_owned(),
        source: SummarySource::Saved,
        services: vec!["api".to_owned()],
        data_stores: vec!["PostgreSQL".to_owned()],
        caches_only: false,
        externals: vec!["Stripe".to_owned()],
        counts: model::ArchSummary {
            services: 1,
            data_stores: 1,
            external_systems: 1,
            ..model::ArchSummary::default()
        },
        drift: Some(Drift {
            added: 1,
            removed: 2,
        }),
    };
    let counts = serde_json::to_value(summary.counts).unwrap();
    wire(
        &summary,
        &json!({
            "root": "/work/shop",
            "source": "saved",
            "services": ["api"],
            "dataStores": ["PostgreSQL"],
            "cachesOnly": false,
            "externals": ["Stripe"],
            "counts": counts,
            "drift": { "added": 1, "removed": 2 },
        }),
    );
    let quick = RootSummary {
        source: SummarySource::Quick,
        drift: None,
        ..summary
    };
    let json = serde_json::to_value(&quick).unwrap();
    assert!(json.get("drift").is_none());
}
