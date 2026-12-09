//! The notices: merging cargo-about's lists, the text layout, the source lines MPL-2.0 asks
//! for, the configured targets and the committed copies of Gitaverse's own licences.

use serde_json::json;

use super::*;

fn krate(name: &str, version: &str, repository: Option<&str>) -> Value {
    json!({
        "id": format!("registry+https://github.com/rust-lang/crates.io-index#{name}@{version}"),
        "name": name,
        "version": version,
        "repository": repository,
        "homepage": null,
    })
}

fn licence(name: &str, id: &str, text: &str, crates: &[Value]) -> Value {
    let used_by: Vec<Value> = crates
        .iter()
        .map(|c| json!({ "crate": c, "path": null }))
        .collect();
    json!({ "name": name, "id": id, "text": text, "used_by": used_by })
}

fn output(licences: &[Value]) -> Value {
    json!({ "overview": [], "licenses": licences, "crates": [] })
}

fn users(l: &Licence) -> Vec<&str> {
    l.used_by.iter().map(|c| c.name.as_str()).collect()
}

#[test]
fn merges_the_programs_lists_one_entry_per_licence_text_sorted_by_id() {
    let serde = krate("serde", "1.0.0", Some("https://github.com/serde-rs/serde"));
    let clap = krate("clap", "4.6.7", None);
    let ring = krate("ring", "0.17.14", None);
    let desktop = output(&[
        licence(
            "MIT License",
            "MIT",
            "MIT text\n",
            std::slice::from_ref(&serde),
        ),
        licence("ISC License", "ISC", "ISC text\n", &[ring]),
    ]);
    let core = output(&[licence("MIT License", "MIT", "MIT text\n", &[clap, serde])]);
    let merged = merge(&[desktop, core]).unwrap();
    let ids: Vec<&str> = merged.iter().map(|l| l.id.as_str()).collect();
    assert_eq!(ids, ["ISC", "MIT"]);
    // Both programs use serde: listed once; crates in package-id order.
    assert_eq!(users(&merged[1]), ["clap", "serde"]);
}

#[test]
fn texts_of_one_licence_stay_apart_and_keep_cargo_abouts_order() {
    let a = krate("a", "1.0.0", None);
    let b = krate("b", "1.0.0", None);
    let merged = merge(&[output(&[
        licence("MIT License", "MIT", "Copyright (c) B\n", &[b]),
        licence("MIT License", "MIT", "Copyright (c) A\n", &[a]),
    ])])
    .unwrap();
    assert_eq!(merged.len(), 2);
    // Grouped by name, then text, as cargo-about's maps are.
    assert_eq!(users(&merged[0]), ["a"]);
    assert_eq!(users(&merged[1]), ["b"]);
}

#[test]
fn renders_cargo_abouts_layout_with_the_overview_by_crate_count() {
    let merged = merge(&[output(&[
        licence(
            "Apache License 2.0",
            "Apache-2.0",
            "APACHE\n",
            &[krate("x", "1.0.0", None)],
        ),
        licence(
            "MIT License",
            "MIT",
            "MIT\r\nTEXT",
            &[krate("y", "2.0.0", None), krate("z", "0.1.0", None)],
        ),
    ])])
    .unwrap();
    let rule = "=".repeat(80);
    let thin = "-".repeat(80);
    assert_eq!(
        render("HEADER\n", &merged),
        format!(
            "HEADER\n\nOverview:\n  MIT License (MIT), crates: 2\n  Apache License 2.0 (Apache-2.0), \
             crates: 1\n{rule}\nApache License 2.0 (Apache-2.0)\nUsed by: x 1.0.0\n{thin}\n\nAPACHE\n\n\
             {rule}\nMIT License (MIT)\nUsed by: y 2.0.0, z 0.1.0\n{thin}\n\nMIT\nTEXT\n"
        )
    );
}

#[test]
fn crates_under_the_mozilla_public_license_say_where_their_source_is() {
    let option_ext = krate(
        "option-ext",
        "0.2.0",
        Some("https://github.com/soc/option-ext.git"),
    );
    let merged = merge(&[output(&[licence(
        "Mozilla Public License 2.0",
        "MPL-2.0",
        "MPL\n",
        &[option_ext],
    )])])
    .unwrap();
    let text = render("", &merged);
    assert!(
        text.contains(
            "Used by: option-ext 0.2.0\noption-ext 0.2.0 source: \
             https://crates.io/crates/option-ext/0.2.0 (https://github.com/soc/option-ext)\n---"
        ),
        "{text}"
    );
}

#[test]
fn the_source_is_the_repository_without_dot_git_else_the_homepage() {
    assert_eq!(
        source_of(&json!({ "repository": "https://h/x.git", "homepage": "https://w" })).as_deref(),
        Some("https://h/x")
    );
    assert_eq!(
        source_of(&json!({ "repository": " ", "homepage": "https://w" })).as_deref(),
        Some("https://w")
    );
    assert_eq!(source_of(&json!({ "repository": null })), None);
}

#[test]
fn output_that_is_not_cargo_abouts_json_is_a_parse_error() {
    for bad in [
        json!({}),
        json!({ "licenses": [{ "name": "MIT License", "id": "MIT" }] }),
        json!({ "licenses": [{ "name": "M", "id": "MIT", "text": "", "used_by": [{}] }] }),
    ] {
        assert_eq!(merge(&[bad]).unwrap_err().code(), ErrorCode::ParseError);
    }
}

#[test]
fn reads_the_one_line_targets_array_of_the_configuration() {
    let config = "accepted = [\"MIT\"]\n# targets of releases\ntargets = [\"a-b-c\", \"d-e-f\"]\n";
    assert_eq!(config_targets(config).unwrap(), ["a-b-c", "d-e-f"]);
    for bad in [
        "accepted = []\n",
        "targets = []\n",
        "targets = [\n  \"a\",\n]\n",
    ] {
        assert_eq!(
            config_targets(bad).unwrap_err().code(),
            ErrorCode::ParseError,
            "{bad}"
        );
    }
}

#[test]
fn the_configuration_covers_every_release_target() {
    let config = read_text(&crate::repo_root().join(ABOUT_CONFIG)).unwrap();
    let targets = config_targets(&config).unwrap();
    for target in [
        "x86_64-unknown-linux-gnu",
        "aarch64-unknown-linux-gnu",
        "x86_64-apple-darwin",
        "aarch64-apple-darwin",
        "x86_64-pc-windows-msvc",
    ] {
        assert!(targets.iter().any(|t| t == target), "{target}");
    }
}

#[test]
fn the_header_names_both_programs_and_every_target() {
    let text = header(&["t-one".to_owned(), "t-two".to_owned()]);
    assert!(text.contains("(gitaverse and gitaverse-core)"), "{text}");
    assert!(text.contains("\n  t-one\n  t-two\n"), "{text}");
    assert!(
        text.contains(&format!("cargo-about {ABOUT_VERSION}")),
        "{text}"
    );
    assert!(text.ends_with('\n'));
}

#[test]
fn the_packaged_copies_of_gitaverses_licences_match_the_root_files() {
    let root = crate::repo_root();
    for name in OWN_LICENCES {
        let original = std::fs::read(root.join(name)).unwrap();
        let copy = std::fs::read(root.join(LICENCES_DIR).join(name)).unwrap();
        assert!(
            original == copy,
            "{LICENCES_DIR}/{name} differs from {name}: run `cargo xtask notices`"
        );
    }
}
