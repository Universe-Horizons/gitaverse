//! The schema lint and the service's pure helpers. The service itself runs against a real
//! repository in `tests/analysis_int.rs`.

use std::collections::BTreeSet;

use serde_json::Value;

use super::*;

/// Structured-output limits the schema must respect (checked against the API reference on
/// 2026-10-31): objects closed and fully required, no recursion, no numeric or length bounds.
const MAX_DEPTH: usize = 12;
const MAX_PROPERTIES: usize = 100;
const MAX_ENUM_VALUES: usize = 20;

fn walk(v: &Value, depth: usize, props: &mut usize, enums: &mut usize) {
    assert!(depth <= MAX_DEPTH, "schema nested deeper than {MAX_DEPTH}");
    let Some(o) = v.as_object() else {
        return;
    };
    for forbidden in [
        "$ref",
        "$defs",
        "definitions",
        "minLength",
        "maxLength",
        "minimum",
        "maximum",
        "exclusiveMinimum",
        "exclusiveMaximum",
        "pattern",
        "minItems",
        "maxItems",
        "uniqueItems",
        "oneOf",
        "anyOf",
        "allOf",
    ] {
        assert!(!o.contains_key(forbidden), "{forbidden} in {v}");
    }
    if let Some(e) = o.get("enum").and_then(Value::as_array) {
        *enums += e.len();
        assert!(e.len() <= MAX_ENUM_VALUES);
    }
    if o.get("type").and_then(Value::as_str) == Some("object") {
        assert_eq!(
            o.get("additionalProperties"),
            Some(&Value::Bool(false)),
            "{v}"
        );
        let properties = o
            .get("properties")
            .and_then(Value::as_object)
            .expect("properties");
        let names: BTreeSet<&str> = properties.keys().map(String::as_str).collect();
        let required: BTreeSet<&str> = o
            .get("required")
            .and_then(Value::as_array)
            .expect("required")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert_eq!(names, required, "every property is required");
        *props += names.len();
        for p in properties.values() {
            walk(p, depth + 1, props, enums);
        }
    }
    if let Some(items) = o.get("items") {
        walk(items, depth + 1, props, enums);
    }
}

#[test]
fn the_output_schema_respects_the_structured_output_limits() {
    let schema: Value = serde_json::from_str(SCHEMA).expect("valid JSON");
    let (mut props, mut enums) = (0, 0);
    walk(&schema, 0, &mut props, &mut enums);
    assert!(props <= MAX_PROPERTIES, "{props} properties");
    assert_eq!(enums, 3 + 7 + 3);
    assert_eq!(
        schema["required"],
        serde_json::json!(["verdict", "impact", "ledger", "tour"])
    );
}

fn collected(path: &str, lines: usize) -> CollectedFile {
    use gitaverse_domain::{DiffLine, DiffLineKind, Hunk, HunkHeader};
    CollectedFile {
        path: Arc::from(path),
        orig_path: None,
        status: DiffStatus::Modified,
        hunks: vec![Hunk {
            header: HunkHeader {
                old_start: 1,
                old_lines: 0,
                new_start: 1,
                new_lines: 0,
                section: None,
            },
            lines: (0..lines)
                .map(|i| DiffLine {
                    kind: DiffLineKind::Add,
                    text: format!("line {i:05}"),
                    old_no: None,
                    new_no: Some(1),
                    no_newline: None,
                })
                .collect(),
        }],
        old_text: None,
        new_text: None,
        layer: Arc::from("Core"),
    }
}

#[test]
fn drops_docs_then_tests_then_the_largest_code_files() {
    let files = vec![
        collected("src/big.rs", 400),
        collected("src/small.rs", 10),
        collected("tests/flow.rs", 100),
        collected("docs/guide.md", 50),
    ];
    let ev = futures_lite::future::block_on(extract(
        &crate::evidence::InlinePool,
        &files,
        &Arc::new(LayerMap::default_rules()),
        Budget::default(),
    ));
    let docs_only = choose_drops(&files, &ev, 1_010, 1_000);
    assert_eq!(
        docs_only,
        [Arc::from("docs/guide.md")].into_iter().collect()
    );
    let more = choose_drops(&files, &ev, 1_400, 1_000);
    assert!(more.contains("docs/guide.md") && more.contains("tests/flow.rs"));
    assert!(!more.contains("src/small.rs"));
    let all = choose_drops(&files, &ev, 100_000, 1_000);
    assert_eq!(all.len(), 4);
}

#[test]
fn repository_keys_are_short_hashes_of_the_worktree() {
    let info: RepositoryInfo = serde_json::from_value(serde_json::json!({
        "id": "r1", "worktree": "/home/u/repo", "gitDir": "/home/u/repo/.git",
        "commonDir": "/home/u/repo/.git", "isBare": false, "isShallow": false, "objectFormat": "sha1"
    }))
    .unwrap_or_else(|e| panic!("fixture: {e}"));
    let k = repo_key(&info);
    assert_eq!(k.len(), 16);
    assert!(k.chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(repo_path(&info), "/home/u/repo");
}

#[test]
fn the_cache_key_changes_with_every_input_that_changes_the_answer() {
    let oid = Oid::parse("0123456789abcdef0123456789abcdef01234567").unwrap();
    let target = Target::Commit(oid);
    let rendered = Rendered {
        system: Vec::new(),
        user: Vec::new(),
        payload_identity: "data".into(),
    };
    let base = AnalysisSettings::default();
    let key = |s: &AnalysisSettings, t: &Target, ex: &[Excluded]| {
        AnalysisService::result_key("repo", t, &rendered, s, ex)
    };
    let k0 = key(&base, &target, &[]);
    assert_eq!(k0, key(&base, &target, &[]), "deterministic");
    let mut model = base.clone();
    model.model = "claude-sonnet-5-5".into();
    let mut effort = base.clone();
    effort.effort = Effort::High;
    let mut limit = base.clone();
    limit.max_input_tokens = 20_000;
    let mut layers = base.clone();
    layers.layers =
        Arc::new(LayerMap::from_spec(&[("All".to_owned(), vec!["**".to_owned()])]).unwrap());
    let excluded = [Excluded {
        path: Arc::from("a.rs"),
        reason: ExcludeReason::UserExcluded,
        detail: None,
        overridable: true,
    }];
    let others = [
        key(&model, &target, &[]),
        key(&effort, &target, &[]),
        key(&limit, &target, &[]),
        key(&layers, &target, &[]),
        key(&base, &target, &excluded),
        key(&base, &Target::Staged, &[]),
    ];
    let unique: BTreeSet<&String> = others.iter().chain(std::iter::once(&k0)).collect();
    assert_eq!(unique.len(), others.len() + 1);
}
