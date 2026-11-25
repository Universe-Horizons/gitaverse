//! "What's new" (F-148): reading the changelog, entry identities, the views and inline text.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use super::*;

const FIXTURE: &str = "# Changelog\r
\r
All notable changes are listed here. This intro is not an entry.\r
\r
## [Unreleased]\r
\r
### Added\r
\r
- **Folders open without git** (F-028; [desktop-ui.md](docs/desktop-ui.md)): a folder tab\r
  with its home and `Initialize git repository`.\r
  - The home lists the folder's files.\r
    - Hidden files are counted, not listed.\r
  - Imagination works in it.\r
\r
  A second paragraph of the same entry.\r
- Imagination pages turn with the arrow keys.\r
\r
### Fixed\r
\r
- The diff pane keeps its scroll position.\r
\r
<!-- a comment that is not an entry\r
- still a comment -->\r
\r
## [0.1.0] - 2026-01-01\r
\r
### Added\r
\r
- The first release.\r
\r
[0.1.0]: https://example.invalid/releases/0.1.0\r
";

fn notes() -> ReleaseNotes {
    parse_changelog(FIXTURE)
}

fn entries(n: &ReleaseNotes) -> Vec<&NotesEntry> {
    n.releases
        .iter()
        .flat_map(|r| r.groups.iter())
        .flat_map(|g| g.entries.iter())
        .collect()
}

fn build() -> BuildInfo {
    BuildInfo::new("0.0.0", Some("0123456789ab"), FIXTURE)
}

#[test]
fn parses_releases_groups_entries_nested_bullets_and_paragraphs() {
    let n = notes();
    let titles: Vec<&str> = n.releases.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Unreleased", "0.1.0 - 2026-01-01"]);
    let unreleased = &n.releases[0];
    let headings: Vec<&str> = unreleased
        .groups
        .iter()
        .map(|g| g.heading.as_str())
        .collect();
    assert_eq!(headings, ["Added", "Fixed"]);
    let added = &unreleased.groups[0].entries;
    assert_eq!(added.len(), 2);
    assert_eq!(
        added[0].text,
        "**Folders open without git** (F-028; [desktop-ui.md](docs/desktop-ui.md)): a folder tab \
         with its home and `Initialize git repository`."
    );
    assert_eq!(
        added[0].details,
        [
            NotesDetail::Bullet {
                depth: 1,
                text: "The home lists the folder's files.".into()
            },
            NotesDetail::Bullet {
                depth: 2,
                text: "Hidden files are counted, not listed.".into()
            },
            NotesDetail::Bullet {
                depth: 1,
                text: "Imagination works in it.".into()
            },
            NotesDetail::Paragraph("A second paragraph of the same entry.".into()),
        ]
    );
    assert_eq!(added[1].text, "Imagination pages turn with the arrow keys.");
    // The HTML comment and the link reference are not entries.
    assert_eq!(unreleased.groups[1].entries.len(), 1);
    assert_eq!(n.releases[1].groups[0].entries.len(), 1);
    assert_eq!(entries(&n).len(), 4);
}

#[test]
fn an_entry_before_any_group_goes_to_changes_and_a_fence_is_one_paragraph() {
    let n = parse_changelog(
        "## 1.0\n- Plain entry.\n\n  ```\n  let a = 1;\n  ```\n- Next entry\ncontinued lazily.\n",
    );
    let group = &n.releases[0].groups[0];
    assert_eq!(group.heading, "Changes");
    assert_eq!(group.entries.len(), 2);
    assert_eq!(
        group.entries[0].details,
        [NotesDetail::Paragraph("  let a = 1;".into())]
    );
    assert_eq!(group.entries[1].text, "Next entry continued lazily.");
}

#[test]
fn every_top_level_bullet_of_the_real_changelog_is_one_entry() {
    let text = include_str!("../../../../CHANGELOG.md");
    let mut in_groups = false;
    let mut bullets = 0;
    let mut fenced = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        }
        if line.starts_with("### ") {
            in_groups = true;
        }
        if in_groups && !fenced && line.starts_with("- ") {
            bullets += 1;
        }
    }
    let n = parse_changelog(text);
    assert!(bullets > 0);
    assert_eq!(entries(&n).len(), bullets);
    let ids: std::collections::BTreeSet<EntryId> = entries(&n).iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), bullets, "identities are unique");
}

#[test]
fn the_identity_survives_a_new_sub_bullet_and_a_release_cut() {
    let before = parse_changelog("## [Unreleased]\n### Added\n- Tabs reopen.\n");
    let after = parse_changelog(
        "## [0.1.0] - 2026-02-01\n### Changed\n- Tabs   reopen.\n  - Also the window.\n",
    );
    let (a, b) = (entries(&before)[0], entries(&after)[0]);
    assert_eq!(a.id, b.id);
    assert_ne!(a.content, b.content);
    // Markup alone does not change the identity either.
    let bold = parse_changelog("## x\n- **Tabs** reopen.\n");
    assert_eq!(entries(&bold)[0].id, a.id);
}

#[test]
fn the_identity_changes_when_the_start_of_the_entry_changes() {
    let a = parse_changelog("## x\n- Tabs reopen.\n");
    let b = parse_changelog("## x\n- Tabs come back.\n");
    assert_ne!(entries(&a)[0].id, entries(&b)[0].id);
    // Past the first 80 characters, it does not.
    let long = "a".repeat(IDENTITY_CHARS);
    let c = parse_changelog(&format!("## x\n- {long} one\n"));
    let d = parse_changelog(&format!("## x\n- {long} two\n"));
    assert_eq!(entries(&c)[0].id, entries(&d)[0].id);
}

#[test]
fn two_entries_with_the_same_start_get_distinct_ids() {
    let n = parse_changelog("## x\n### Added\n- Same.\n### Fixed\n- Same.\n- Same.\n");
    let ids: Vec<EntryId> = entries(&n).iter().map(|e| e.id).collect();
    assert_eq!(ids.len(), 3);
    assert_ne!(ids[0], ids[1]);
    assert_ne!(ids[1], ids[2]);
    assert_ne!(ids[0], ids[2]);
    assert_eq!(
        ids,
        parse_changelog("## x\n### Added\n- Same.\n### Fixed\n- Same.\n- Same.\n")
            .releases
            .iter()
            .flat_map(|r| r.groups.iter())
            .flat_map(|g| g.entries.iter().map(|e| e.id))
            .collect::<Vec<_>>()
    );
}

#[test]
fn a_new_entry_with_the_same_start_leaves_the_older_id_alone() {
    let before = parse_changelog("## x\n### Added\n- Same.\n");
    let after = parse_changelog("## x\n### Added\n- Same.\n- Same.\n");
    let old = entries(&before)[0].id;
    let ids: Vec<EntryId> = entries(&after).iter().map(|e| e.id).collect();
    // The newer entry on top is the one numbered.
    assert_eq!(ids[1], old);
    assert_ne!(ids[0], old);
}

#[test]
fn fnv1a64_matches_the_reference_vectors() {
    assert_eq!(fnv1a64(b""), 0xcbf2_9ce4_8422_2325);
    assert_eq!(fnv1a64(b"a"), 0xaf63_dc4c_8601_ec8c);
    assert_eq!(fnv1a64(b"foobar"), 0x8594_4171_f739_67e8);
}

#[test]
fn hashes_read_back_from_their_hex_form() {
    let id = EntryId(0x00ab_cdef_0123_4567);
    assert_eq!(id.to_hex(), "00abcdef01234567");
    assert_eq!(EntryId::from_hex(&id.to_hex()), Some(id));
    assert_eq!(EntryId::from_hex("abc"), None);
    assert_eq!(EntryId::from_hex("00ABCDEF01234567"), None);
}

#[test]
fn new_since_lists_new_and_updated_entries_grouped_in_file_order() {
    let n = notes();
    let all = entries(&n);
    let mut seen = record(&n, &build(), &[], 0);
    // The folders entry was seen with other text; the arrow keys entry was never seen.
    seen.entries.insert(all[0].id, all[0].content ^ 1);
    seen.entries.remove(&all[1].id);
    let view = new_since(&n, &seen);
    assert_eq!(view.mode, WhatsNewMode::New);
    assert_eq!(view.groups.len(), 1);
    assert_eq!(view.groups[0].heading, "Added");
    let shown: Vec<(EntryId, bool)> = view.groups[0]
        .entries
        .iter()
        .map(|e| (e.entry.id, e.updated))
        .collect();
    assert_eq!(shown, [(all[0].id, true), (all[1].id, false)]);
    assert_eq!(view.ids(), [all[0].id, all[1].id]);
    assert_eq!(view.len(), 2);
    // Entries of two releases name their release.
    seen.entries.remove(&all[3].id);
    let view = new_since(&n, &seen);
    let headings: Vec<&str> = view.groups.iter().map(|g| g.heading.as_str()).collect();
    assert_eq!(
        headings,
        ["Unreleased · Added", "0.1.0 - 2026-01-01 · Added"]
    );
}

#[test]
fn nothing_new_is_an_empty_view() {
    let n = notes();
    let view = new_since(&n, &record(&n, &build(), &[], 0));
    assert!(view.is_empty());
    assert!(view.groups.is_empty());
}

#[test]
fn latest_takes_the_first_entries_of_each_group_of_the_newest_release() {
    let n = notes();
    let view = latest(&n, 1);
    assert_eq!(view.mode, WhatsNewMode::Latest);
    let shown: Vec<(&str, usize)> = view
        .groups
        .iter()
        .map(|g| (g.heading.as_str(), g.entries.len()))
        .collect();
    assert_eq!(shown, [("Added", 1), ("Fixed", 1)]);
    assert_eq!(latest(&n, LATEST_PER_GROUP).len(), 3);
    assert!(latest(&ReleaseNotes::default(), 5).is_empty());
    // An empty Unreleased section is skipped.
    let cut = parse_changelog("## [Unreleased]\n### Added\n## [1.0]\n### Added\n- One.\n");
    assert_eq!(latest(&cut, 5).len(), 1);
}

#[test]
fn last_shown_skips_entries_that_are_gone() {
    let n = notes();
    let all = entries(&n);
    let seen = SeenNotes {
        last_shown: vec![EntryId(7), all[2].id],
        ..SeenNotes::default()
    };
    let view = last_shown(&n, &seen).unwrap();
    assert_eq!(view.mode, WhatsNewMode::LastShown);
    assert_eq!(view.ids(), [all[2].id]);
    let gone = SeenNotes {
        last_shown: vec![EntryId(7)],
        ..SeenNotes::default()
    };
    assert_eq!(last_shown(&n, &gone), None);
}

#[test]
fn record_caps_at_seen_max() {
    use std::fmt::Write as _;
    let mut text = String::from("## x\n### Added\n");
    for i in 0..SEEN_MAX + 10 {
        let _ = writeln!(text, "- Entry number {i}.");
    }
    let n = parse_changelog(&text);
    let shown: Vec<EntryId> = (0..SEEN_MAX as u64 + 3).map(EntryId).collect();
    let r = record(&n, &build(), &shown, 42);
    assert_eq!(r.entries.len(), SEEN_MAX);
    assert_eq!(r.last_shown.len(), SEEN_MAX);
    assert_eq!(r.recorded_at_ms, 42);
    assert_eq!(r.build, "0.0.0+0123456789ab");
    // The first entries in file order are the ones kept.
    let first = entries(&n)[0].id;
    let last = entries(&n)[SEEN_MAX + 9].id;
    assert!(r.entries.contains_key(&first));
    assert!(!r.entries.contains_key(&last));
    let again = SeenNotes {
        recorded_at_ms: 99,
        ..r.clone()
    };
    assert!(again.same_as(&r));
}

#[test]
fn inline_runs_strip_bold_code_and_links() {
    let (plain, runs) = inline_runs("**Bold** and é `code` in [the docs](docs/a.md).");
    assert_eq!(plain, "Bold and é code in the docs.");
    let code_at = plain.find("code").unwrap();
    assert_eq!(
        runs,
        [
            (0..4, InlineStyle::Strong),
            (code_at..code_at + 4, InlineStyle::Code)
        ]
    );
    assert!(plain.is_char_boundary(code_at));
    // Code inside bold stays code; the bold goes around it.
    let (plain, runs) = inline_runs("**run `make` now**");
    assert_eq!(plain, "run make now");
    assert_eq!(
        runs,
        [
            (0..4, InlineStyle::Strong),
            (4..8, InlineStyle::Code),
            (8..12, InlineStyle::Strong)
        ]
    );
    // Markup inside code is verbatim, and a link label keeps its code.
    let (plain, runs) = inline_runs("`**x**` [`y`](z)");
    assert_eq!(plain, "**x** y");
    assert_eq!(runs, [(0..5, InlineStyle::Code), (6..7, InlineStyle::Code)]);
    assert_eq!(inline_runs("__under__").0, "under");
}

#[test]
fn unpaired_markers_stay_text() {
    assert_eq!(inline_runs("a ** b").0, "a ** b");
    assert_eq!(inline_runs("a ` b").0, "a ` b");
    assert_eq!(inline_runs("[label] (x)").0, "[label] (x)");
    assert_eq!(inline_runs("a * b _c_").0, "a * b _c_");
    assert!(inline_runs("a ** b").1.is_empty());
}

#[test]
fn escaped_markers_stay_literal() {
    let (plain, runs) = inline_runs(r"\*\*not bold\*\* and \`not code\` \[x](y) a\b");
    assert_eq!(plain, r"**not bold** and `not code` [x](y) a\b");
    assert!(runs.is_empty());
}

#[test]
fn build_ids_use_the_commit_or_a_changelog_hash() {
    let b = BuildInfo::new("0.0.0", Some("0123456789ab"), "anything");
    assert_eq!(b.id, "0.0.0+0123456789ab");
    assert_eq!(b.commit.as_deref(), Some("0123456789ab"));
    for commit in [None, Some(""), Some("  ")] {
        let b = BuildInfo::new("0.0.0", commit, "## x\n");
        assert_eq!(b.commit, None);
        assert_eq!(b.id, format!("0.0.0+cl{:016x}", fnv1a64(b"## x\n")));
    }
    assert_ne!(
        BuildInfo::new("0.0.0", None, "a").id,
        BuildInfo::new("0.0.0", None, "b").id
    );
}
