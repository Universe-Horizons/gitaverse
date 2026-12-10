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
