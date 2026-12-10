use gitaverse_arch_export::FileWrite;

use super::*;

fn write(path: &str, after: &str, change: FileChange) -> FileWrite {
    FileWrite {
        path: path.to_owned(),
        before: None,
        after: after.to_owned(),
        change,
        region_lines: 1,
    }
}

fn region(body: &str) -> String {
    format!("# Title\n\n{START_MARKER}\n{body}{END_MARKER}\n")
}

#[test]
fn every_change_of_the_export_crate_has_its_record() {
    let pairs = [
        (FileChange::NewFile, ExportChange::NewFile),
        (FileChange::RegionAdded, ExportChange::RegionAdded),
        (FileChange::RegionReplaced, ExportChange::RegionReplaced),
        (FileChange::LinkAdded, ExportChange::LinkAdded),
        (FileChange::LinkReplaced, ExportChange::LinkReplaced),
        (FileChange::Unchanged, ExportChange::Unchanged),
    ];
    for (from, to) in pairs {
        assert_eq!(change_of(from), to);
    }
    let f = file_of(&FileWrite {
        before: Some("old\n".to_owned()),
        ..write("README.md", "a\nb\nc\n", FileChange::RegionAdded)
    });
    assert_eq!(
        f,
        ExportFile {
            path: "README.md".to_owned(),
            exists: true,
            change: ExportChange::RegionAdded,
            lines: 3,
            region_lines: 1,
        }
    );
}

#[test]
fn a_planned_document_with_a_diagram_that_would_not_render_is_refused() {
    let good = region("```mermaid\nflowchart LR\n  a --> b\n```\n");
    let bad = region("```mermaid\nnot-a-diagram\n  a --> b\n```\n");
    assert!(check_documents(&[write("docs/architecture.md", &good, FileChange::NewFile)]).is_ok());
    let e = check_documents(&[
        write("docs/architecture.md", &good, FileChange::NewFile),
        write("docs/other.md", &bad, FileChange::RegionReplaced),
    ])
    .unwrap_err();
    assert_eq!(e.code(), ErrorCode::Internal);
    assert_eq!(e.message().key, "architecture.export.lint");
    let param = |name: &str| match e.message().param(name) {
        Some(gitaverse_kernel::MessageParam::Text(t)) => Some(t.clone()),
        _ => None,
    };
    assert_eq!(param("path").as_deref(), Some("docs/other.md"));
    assert_eq!(param("block").as_deref(), Some("1"));
    assert_eq!(param("rule").as_deref(), Some("keyword"));
}

#[test]
fn only_the_generated_region_of_a_changed_file_is_linted() {
    // The user's own diagram outside the region is not ours to judge.
    let theirs = format!(
        "```mermaid\nnot-a-diagram\n```\n\n{}",
        region("```mermaid\nflowchart LR\n  a --> b\n```\n")
    );
    assert!(check_documents(&[write("README.md", &theirs, FileChange::RegionAdded)]).is_ok());
    // A file the export leaves unchanged, or one with a link line only, is not checked.
    let bad = region("```mermaid\nnot-a-diagram\n```\n");
    assert!(check_documents(&[write("README.md", &bad, FileChange::Unchanged)]).is_ok());
    assert!(check_documents(&[write("README.md", "See it.\n", FileChange::LinkAdded)]).is_ok());
}

#[test]
fn a_choice_names_its_target_and_a_custom_path_is_checked() {
    assert_eq!(
        target_of(&ExportChoice::Readme).unwrap(),
        ExportTarget::Readme
    );
    assert_eq!(
        target_of(&ExportChoice::Docs).unwrap(),
        ExportTarget::Docs {
            path: DOCS_PATH.to_owned()
        }
    );
    assert_eq!(
        target_of(&ExportChoice::Other("docs/system.md".to_owned())).unwrap(),
        ExportTarget::Docs {
            path: "docs/system.md".to_owned()
        }
    );
    assert_eq!(
        target_of(&ExportChoice::Other("README.md".to_owned())).unwrap(),
        ExportTarget::Readme
    );
    for bad in [
        "../system.md",
        "/tmp/system.md",
        "docs/system.txt",
        "docs/../x.md",
    ] {
        let e = target_of(&ExportChoice::Other(bad.to_owned())).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument, "{bad}");
    }
    assert_eq!(document_of(&ExportTarget::Readme), (README, ""));
    assert_eq!(
        document_of(&ExportTarget::Docs {
            path: "docs/a/b.md".to_owned()
        }),
        ("docs/a/b.md", "docs/a")
    );
}

#[test]
fn the_recommendation_follows_the_readme_and_the_saved_preferences() {
    let prefs = ExportPrefs::default();
    assert_eq!(recommended(Some("# Short\n"), &prefs), ExportChoice::Readme);
    assert_eq!(recommended(None, &prefs), ExportChoice::Docs);
    let long = "line\n".repeat(200);
    assert_eq!(recommended(Some(&long), &prefs), ExportChoice::Docs);
    let custom = ExportPrefs {
        target: Some("docs/system.md".into()),
        ..ExportPrefs::default()
    };
    assert_eq!(
        recommended(Some("# Short\n"), &custom),
        ExportChoice::Other("docs/system.md".to_owned())
    );
    // A saved target outside the folder is ignored.
    let outside = ExportPrefs {
        target: Some("../elsewhere.md".into()),
        ..ExportPrefs::default()
    };
    assert_eq!(sane_prefs(&outside).target, None);
    assert_eq!(sane_prefs(&custom), custom);
    let readme = ExportPrefs {
        target: Some(README.into()),
        ..ExportPrefs::default()
    };
    assert_eq!(sane_prefs(&readme), readme);
}

#[test]
fn a_readme_that_holds_the_region_is_measured_without_it() {
    let prefs = ExportPrefs::default();
    let body = "```mermaid\nflowchart LR\n  a --> b\n```\n".repeat(60);
    let readme = format!("# Short\n\n{START_MARKER}\n{body}{END_MARKER}\n");
    assert!(readme.lines().count() > 150);
    assert_eq!(recommended(Some(&readme), &prefs), ExportChoice::Readme);
}
