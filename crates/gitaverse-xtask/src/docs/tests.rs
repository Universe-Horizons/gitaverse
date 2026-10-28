//! The Markdown checks: link extraction, path resolution and the command.

use super::*;

#[test]
fn finds_inline_image_and_reference_links_with_their_lines() {
    let text = "# T\n\nSee [a](a.md) and ![b](img/b.png \"title\").\n\n[ref]: ../c.md\n";
    assert_eq!(
        link_targets(text),
        vec![
            (3, "a.md".to_owned()),
            (3, "img/b.png".to_owned()),
            (5, "../c.md".to_owned()),
        ]
    );
}

#[test]
fn skips_links_in_code_spans_and_fenced_blocks() {
    let text = "`[x](gone.md)` and ``[y](gone.md)`` but [z](here.md)\n\
                ````sh\n[w](gone.md)\n```\n[x](still-code.md)\n````\n[v](after.md)\n\
                ~~~\n[u](gone.md)\n~~~\n";
    assert_eq!(
        link_targets(text),
        vec![(1, "here.md".to_owned()), (7, "after.md".to_owned())]
    );
}

#[test]
fn splits_targets_into_path_and_fragment_and_skips_urls() {
    let split = |t: &str| split_target(t);
    assert_eq!(split("https://example.com/x.md"), None);
    assert_eq!(split("mailto:someone@example.com"), None);
    assert_eq!(split("#"), None);
    assert_eq!(split("?q"), None);
    assert_eq!(split("a.md"), Some(("a.md".to_owned(), None)));
    assert_eq!(
        split("a.md#part"),
        Some(("a.md".to_owned(), Some("part".to_owned())))
    );
    assert_eq!(
        split("#section"),
        Some((String::new(), Some("section".to_owned())))
    );
    assert_eq!(split("my%20file.md"), Some(("my file.md".to_owned(), None)));
}

#[test]
fn anchors_follow_the_github_rule() {
    assert_eq!(anchor_of("15.8 Build environment"), "158-build-environment");
    assert_eq!(
        anchor_of("History: the Electron prototype"),
        "history-the-electron-prototype"
    );
    assert_eq!(
        anchor_of("`check` and `check-docs`"),
        "check-and-check-docs"
    );
    assert_eq!(anchor_of("Wave 6: GPUI app"), "wave-6-gpui-app");
    let text =
        "# Title\n## Parity\n```\n## Not a heading\n```\n## Parity\n#NoSpace\n### Notes ###\n";
    let anchors = heading_anchors(text);
    let mut sorted: Vec<&str> = anchors.iter().map(String::as_str).collect();
    sorted.sort_unstable();
    assert_eq!(sorted, vec!["notes", "parity", "parity-1", "title"]);
}

#[test]
fn resolves_dot_segments_lexically() {
    assert_eq!(
        resolve(Path::new("/r/docs/a"), "../b/./c.md"),
        PathBuf::from("/r/docs/b/c.md")
    );
}

fn write(root: &Path, name: &str, text: &str) {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn reports_broken_links_and_non_markdown_files_under_docs() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    write(
        root,
        "README.md",
        "# Gitaverse\n[ok](docs/a.md) [dir](docs/) [gone](packages/x/) [root](/docs/a.md#top) [web](https://x.y)\n",
    );
    write(
        root,
        "docs/a.md",
        "# A\n## Top\n[up](../README.md#gitaverse)\n[missing](b.md)\n[here](#top) [gone](#nowhere)\n",
    );
    write(root, "docs/diagram.svg", "<svg/>");
    write(root, "target/skipped.md", "[gone](nowhere.md)\n");
    write(root, ".hidden/skipped.md", "[gone](nowhere.md)\n");
    write(root, ".github/notes.md", "[gone](nowhere.md)\n");

    let report = check(root).unwrap();
    assert_eq!(report.files, 3);
    assert_eq!(report.links, 7);
    assert_eq!(report.anchors, 4);
    assert_eq!(
        report.findings,
        vec![
            Finding {
                file: ".github/notes.md".to_owned(),
                line: 1,
                message: "broken relative link `nowhere.md`".to_owned(),
            },
            Finding {
                file: "README.md".to_owned(),
                line: 2,
                message: "broken relative link `packages/x/`".to_owned(),
            },
            Finding {
                file: "docs/a.md".to_owned(),
                line: 4,
                message: "broken relative link `b.md`".to_owned(),
            },
            Finding {
                file: "docs/a.md".to_owned(),
                line: 5,
                message: "no heading for the anchor of `#nowhere`".to_owned(),
            },
            Finding {
                file: "docs/diagram.svg".to_owned(),
                line: 0,
                message: "docs/ holds only Markdown (.md) files".to_owned(),
            },
        ]
    );

    let mut out = Vec::new();
    assert_eq!(command(&mut Args::default(), root, &mut out).unwrap(), 1);
    let out = String::from_utf8(out).unwrap();
    assert!(
        out.starts_with("check-docs: 3 Markdown files, 7 relative links, 4 anchors, 5 problems\n")
    );
    assert!(out.contains("  docs/a.md:4: broken relative link `b.md`\n"));
    assert!(out.contains("  docs/diagram.svg: docs/ holds only Markdown (.md) files\n"));
}

#[test]
fn a_clean_tree_exits_0() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "README.md", "[a](docs/a.md)\n");
    write(dir.path(), "docs/a.md", "text\n");
    let mut out = Vec::new();
    assert_eq!(
        command(&mut Args::default(), dir.path(), &mut out).unwrap(),
        0
    );
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "check-docs: 2 Markdown files, 1 relative links, 0 anchors, 0 problems\n"
    );
}
