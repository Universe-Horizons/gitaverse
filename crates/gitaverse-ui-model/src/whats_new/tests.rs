//! "What's new" (F-148): reading the release notes, note identities, the lint, the views,
//! "Show me" and inline text.

#![allow(
    clippy::assert_is_empty,
    reason = "tests: an empty list reads best as is_empty"
)]

use std::fmt::Write as _;

use super::*;
use crate::state::Tab;
use crate::store::initial_state;

/// Two updates: the newest with a New, an Improved and a Fixed note, the older with one New
/// note; the file's title and its rules comment are ignored. CRLF line ends.
const FIXTURE: &str = "# What's new in Gitaverse\r
\r
<!--\r
Rules for people writing notes.\r
### New: Not a note\r
-->\r
\r
## November 2026\r
\r
### New: Open any folder, even without git\r
<!-- id: folders-without-git; icon: folder_open -->\r
A folder that is not a git repository opens in its own tab,\r
with its **drawings**.\r
\r
### Improved: Pages turn with the arrow keys\r
<!-- id: page-keys; show: imagination; rev: 2 -->\r
In Imagination, the arrow keys turn the pages.\r
\r
### Fixed: The shortcuts sheet is readable\r
<!-- id: shortcuts-sheet-columns; show: shortcuts -->\r
Long descriptions wrap. Press **Ctrl+/** to see them.\r
\r
## October 2026\r
\r
### New: Imagination\r
<!-- id: imagination; show: imagination; icon: edit -->\r
Draw next to your code.\r
";

fn notes() -> ReleaseNotes {
    parse_release_notes(FIXTURE)
}

fn keys(n: &ReleaseNotes) -> Vec<&str> {
    n.notes().map(|n| n.key.as_str()).collect()
}

fn build() -> BuildInfo {
    BuildInfo::new("0.0.0", Some("0123456789ab"), FIXTURE)
}

fn note(n: &ReleaseNotes, key: &str) -> ReleaseNote {
    n.notes()
        .find(|n| n.key == key)
        .unwrap_or_else(|| panic!("no note {key}"))
        .clone()
}

fn headings(v: &WhatsNewView) -> Vec<&str> {
    v.groups.iter().map(|g| g.heading).collect()
}

fn shown_keys(v: &WhatsNewView) -> Vec<(&str, bool)> {
    v.groups
        .iter()
        .flat_map(|g| g.entries.iter().map(|e| (e.note.key.as_str(), e.updated)))
        .collect()
}

#[test]
fn parses_updates_kinds_titles_and_settings() {
    let n = notes();
    let titles: Vec<&str> = n.updates.iter().map(|u| u.title.as_str()).collect();
    assert_eq!(titles, ["November 2026", "October 2026"]);
    assert_eq!(
        keys(&n),
        [
            "folders-without-git",
            "page-keys",
            "shortcuts-sheet-columns",
            "imagination"
        ]
    );
    let first = note(&n, "folders-without-git");
    assert_eq!(first.kind, NoteKind::New);
    assert_eq!(first.title, "Open any folder, even without git");
    assert_eq!(
        first.text,
        "A folder that is not a git repository opens in its own tab, with its **drawings**."
    );
    assert_eq!(first.icon.as_deref(), Some("folder_open"));
    assert_eq!(first.show, None);
    assert_eq!(first.rev, 1);
    let keys_note = note(&n, "page-keys");
    assert_eq!(keys_note.kind, NoteKind::Improved);
    assert_eq!(keys_note.show, Some(ShowMe::Imagination));
    assert_eq!(keys_note.rev, 2);
    assert_eq!(keys_note.icon, None);
    let fixed = note(&n, "shortcuts-sheet-columns");
    assert_eq!(fixed.kind, NoteKind::Fixed);
    assert_eq!(fixed.show, Some(ShowMe::Shortcuts));
    assert!(!n.is_empty());
    assert!(ReleaseNotes::default().is_empty());
    assert!(parse_release_notes("# Only a title\n").is_empty());
}

#[test]
fn ids_come_from_the_explicit_id_and_content_from_the_revision() {
    let n = notes();
    let first = note(&n, "folders-without-git");
    assert_eq!(first.id, note_id("folders-without-git"));
    assert_eq!(first.id, EntryId(fnv1a64(b"note:folders-without-git")));
    assert_eq!(first.content, note_content("folders-without-git", 1));
    assert_eq!(
        first.content,
        fnv1a64(b"note:folders-without-git#1"),
        "the content hashes the id and the revision"
    );
    // Rewording keeps the id and the content.
    let reworded = parse_release_notes(
        &FIXTURE.replace("opens in its own tab,", "now opens in a tab of its own,"),
    );
    let again = note(&reworded, "folders-without-git");
    assert_ne!(again.text, first.text);
    assert_eq!((again.id, again.content), (first.id, first.content));
    // A new title keeps them too.
    let retitled = parse_release_notes(&FIXTURE.replace(
        "Open any folder, even without git",
        "Folders open without git",
    ));
    let again = note(&retitled, "folders-without-git");
    assert_eq!((again.id, again.content), (first.id, first.content));
    // Raising rev changes the content only.
    let bumped = parse_release_notes(&FIXTURE.replace(
        "<!-- id: folders-without-git; icon: folder_open -->",
        "<!-- id: folders-without-git; icon: folder_open; rev: 2 -->",
    ));
    let again = note(&bumped, "folders-without-git");
    assert_eq!(again.id, first.id);
    assert_ne!(again.content, first.content);
    assert_eq!(again.content, note_content("folders-without-git", 2));
}

#[test]
fn the_parser_drops_what_it_cannot_use() {
    let text = "### New: Before any section
<!-- id: too-early -->
Dropped.

## November 2026

### New: No settings
Dropped.

### New: No id
<!-- show: shortcuts -->
Dropped.

### New: A bad id
<!-- id: Bad_Id -->
Dropped.

### Changed: An unknown kind
<!-- id: unknown-kind -->
Dropped.

### No kind at all
<!-- id: no-kind -->
Dropped.

### New: Kept
<!-- id: kept; show: nowhere; rev: zero; colour: red -->
Kept, with no Show me and revision 1.

### New: Multi-line settings
<!-- id: multi-line;
show: shortcuts -->
Dropped.

### Fixed: A duplicate
<!-- id: kept -->
Dropped: the newer one above wins.
";
    let n = parse_release_notes(text);
    assert_eq!(keys(&n), ["kept"]);
    let kept = note(&n, "kept");
    assert_eq!(kept.kind, NoteKind::New);
    assert_eq!(kept.show, None);
    assert_eq!(kept.rev, 1);
    assert_eq!(kept.text, "Kept, with no Show me and revision 1.");
}

#[test]
fn lint_accepts_a_good_file_and_reports_each_rule() {
    assert_eq!(lint_release_notes(FIXTURE), []);
    let long_title = "A".repeat(NOTE_TITLE_MAX + 1);
    let long_text = format!("{}.", "word ".repeat(70));
    let text = format!(
        "# Title

### New: Before any section
<!-- id: too-early -->
Text.

## Empty section

## November 2026

### Changed: Unknown kind
<!-- id: unknown-kind -->
Text.

### No kind
<!-- id: no-kind -->
Text.

### New:
<!-- id: empty-title -->
Text.

### New: {long_title}
<!-- id: long-title -->
Text.

### New: No settings
Text.

### New: Multi-line settings
<!-- id: multi-line;
-->
Text.

### New: Bad settings
<!-- id: bad-settings; colour: red; loud -->
Text.

### New: Missing id
<!-- show: shortcuts -->
Text.

### New: Malformed id
<!-- id: Bad_Id -->
Text.

### New: Duplicate id
<!-- id: bad-settings -->
Text.

### New: Bad show and rev
<!-- id: bad-show; show: nowhere; rev: 0 -->
Text.

### New: Empty text
<!-- id: empty-text -->

### New: Long text
<!-- id: long-text -->
{long_text}

### New: Three sentences
<!-- id: three-sentences -->
One. Two! Three?

### New: Developer words
<!-- id: developer-words -->
Run `cargo xtask check` in the crate.
"
    );
    let problems = lint_release_notes(&text);
    let found: Vec<(usize, &str)> = problems
        .iter()
        .map(|p| (p.line, p.message.as_str()))
        .collect();
    let expect: [(usize, &str); 18] = [
        (7, "the section \"Empty section\" has no notes"),
        (3, "the note comes before any \"## \" section"),
        (11, "unknown kind \"Changed\" (use New, Improved or Fixed)"),
        (15, "the heading has no kind (write \"### New: Title\")"),
        (19, "the note has no title"),
        (23, "the title has 61 characters (at most 60)"),
        (
            27,
            "the settings comment (<!-- id: ... -->) must follow the heading",
        ),
        (31, "the settings comment must fit on one line"),
        (36, "unknown setting \"colour\""),
        (
            36,
            "the setting \"loud\" has no \": \" (write \"key: value\")",
        ),
        (40, "the note has no id"),
        (
            44,
            "the id \"Bad_Id\" must be 3 to 48 lowercase letters, digits or hyphens",
        ),
        (48, "the id \"bad-settings\" is used twice"),
        (
            52,
            "unknown show \"nowhere\" (use shortcuts, profile, imagination, init-git, \
             analysis-settings)",
        ),
        (52, "the rev \"0\" must be a positive whole number"),
        (55, "the note has no text"),
        (60, "the text has 351 characters (at most 300)"),
        (64, "the text has 3 sentences (at most 2)"),
    ];
    for (line, message) in expect {
        assert!(
            found.contains(&(line, message)),
            "missing ({line}, {message:?}) in {found:#?}"
        );
    }
    assert!(
        found.contains(&(68, "the text uses the developer term \"`\"")),
        "{found:#?}"
    );
    assert_eq!(found.len(), expect.len() + 1, "{found:#?}");
    assert_eq!(problems[0].to_string(), format!("line 7: {}", expect[0].1));
}

#[test]
fn every_developer_word_is_caught() {
    for word in DEVELOPER_WORDS {
        let text = format!(
            "## November 2026\n### New: A note\n<!-- id: a-note -->\nIt mentions {word} here.\n"
        );
        let problems = lint_release_notes(&text);
        assert_eq!(problems.len(), 1, "{word}: {problems:?}");
        assert!(problems[0].message.contains("developer term"), "{word}");
    }
    // In the title too.
    let problems =
        lint_release_notes("## November 2026\n### New: The crate\n<!-- id: a-note -->\nText.\n");
    assert_eq!(problems.len(), 1, "{problems:?}");
    // A web address with a port is not a developer term.
    assert_eq!(
        lint_release_notes(
            "## November 2026\n### Fixed: Ports\n<!-- id: ports -->\n\
             Addresses such as ssh://git@example.com:2222/team/app.git work.\n"
        ),
        []
    );
}

#[test]
fn new_since_groups_by_kind_in_order() {
    let n = notes();
    let mut seen = record(&n, &build(), &[], 0);
    // Never seen: the October note. Seen at revision 1: page-keys (now 2).
    seen.entries.remove(&note_id("imagination"));
    seen.entries
        .insert(note_id("page-keys"), note_content("page-keys", 1));
    seen.entries.remove(&note_id("shortcuts-sheet-columns"));
    let view = new_since(&n, &seen);
    assert_eq!(view.mode, WhatsNewMode::New);
    assert_eq!(headings(&view), ["New", "Improved", "Fixed"]);
    assert_eq!(
        view.groups.iter().map(|g| g.kind).collect::<Vec<_>>(),
        NoteKind::ALL
    );
    assert_eq!(
        shown_keys(&view),
        [
            ("imagination", false),
            ("page-keys", true),
            ("shortcuts-sheet-columns", false)
        ]
    );
    assert_eq!(view.len(), 3);
    assert_eq!(
        view.ids(),
        [
            note_id("imagination"),
            note_id("page-keys"),
            note_id("shortcuts-sheet-columns")
        ]
    );
    // Everything seen: nothing to list, and no empty groups.
    let all = record(&n, &build(), &[], 0);
    let view = new_since(&n, &all);
    assert!(view.is_empty());
    assert!(view.groups.is_empty());
}

#[test]
fn latest_takes_the_newest_section_and_five_per_kind() {
    let view = latest(&notes(), LATEST_PER_GROUP);
    assert_eq!(view.mode, WhatsNewMode::Latest);
    assert_eq!(
        shown_keys(&view),
        [
            ("folders-without-git", false),
            ("page-keys", false),
            ("shortcuts-sheet-columns", false)
        ]
    );
    // Seven New notes and one Fixed in the newest section: five New and the Fixed.
    let mut text = String::from("## Empty update\n\n## November 2026\n");
    for i in 0..7 {
        let _ = write!(text, "### New: Note {i}\n<!-- id: note-{i} -->\nText.\n");
    }
    text.push_str("### Fixed: A fix\n<!-- id: a-fix -->\nText.\n");
    text.push_str("## October 2026\n### New: Old\n<!-- id: old -->\nText.\n");
    let view = latest(&parse_release_notes(&text), LATEST_PER_GROUP);
    assert_eq!(headings(&view), ["New", "Fixed"]);
    let keys: Vec<&str> = shown_keys(&view).into_iter().map(|(k, _)| k).collect();
    assert_eq!(
        keys,
        ["note-0", "note-1", "note-2", "note-3", "note-4", "a-fix"]
    );
    assert!(latest(&ReleaseNotes::default(), LATEST_PER_GROUP).is_empty());
}

#[test]
fn last_shown_lists_only_notes_still_present() {
    let n = notes();
    let seen = SeenNotes {
        last_shown: vec![note_id("shortcuts-sheet-columns"), EntryId(42)],
        ..SeenNotes::default()
    };
    let view = last_shown(&n, &seen).expect("one note is still there");
    assert_eq!(view.mode, WhatsNewMode::LastShown);
    assert_eq!(shown_keys(&view), [("shortcuts-sheet-columns", false)]);
    let gone = SeenNotes {
        last_shown: vec![EntryId(42)],
        ..SeenNotes::default()
    };
    assert_eq!(last_shown(&n, &gone), None);
}

#[test]
fn record_keeps_every_note_and_what_was_shown() {
    let n = notes();
    let shown = [note_id("page-keys")];
    let r = record(&n, &build(), &shown, 77);
    assert_eq!(r.build, "0.0.0+0123456789ab");
    assert_eq!(r.recorded_at_ms, 77);
    assert_eq!(r.entries.len(), 4);
    assert_eq!(
        r.entries.get(&note_id("page-keys")),
        Some(&note_content("page-keys", 2))
    );
    assert_eq!(r.last_shown, shown);
    let again = SeenNotes {
        recorded_at_ms: 1,
        ..r.clone()
    };
    assert!(again.same_as(&r));
    // At most SEEN_MAX notes.
    let mut text = String::from("## November 2026\n");
    for i in 0..SEEN_MAX + 3 {
        let _ = write!(text, "### New: Note {i}\n<!-- id: note-{i} -->\nText.\n");
    }
    let many = parse_release_notes(&text);
    let ids: Vec<EntryId> = many.notes().map(|n| n.id).collect();
    let r = record(&many, &build(), &ids, 0);
    assert_eq!(r.entries.len(), SEEN_MAX);
    assert_eq!(r.last_shown.len(), SEEN_MAX);
}

#[test]
fn a_record_of_the_old_changelog_shows_every_note_once() {
    let n = notes();
    // An older build kept hashes of changelog entries, none of them a note's id.
    let old = SeenNotes {
        build: "0.0.0+111111111111".to_owned(),
        recorded_at_ms: 1,
        entries: [(EntryId(fnv1a64(b"Folders open without git")), 5)]
            .into_iter()
            .chain((0..40).map(|i| (EntryId(i), i)))
            .collect(),
        last_shown: vec![EntryId(fnv1a64(b"Folders open without git")), EntryId(3)],
    };
    let view = new_since(&n, &old);
    assert_eq!(view.len(), 4, "every note shows");
    assert!(
        view.groups
            .iter()
            .flat_map(|g| g.entries.iter())
            .all(|e| !e.updated),
        "all new, none updated"
    );
    assert_eq!(
        last_shown(&n, &old),
        None,
        "the palette falls back to the latest"
    );
    // Closing records the note ids only; the old hashes are gone.
    let next = record(&n, &build(), &view.ids(), 2);
    let ids: Vec<EntryId> = n.notes().map(|n| n.id).collect();
    assert_eq!(next.entries.keys().copied().collect::<Vec<_>>(), {
        let mut sorted = ids.clone();
        sorted.sort();
        sorted
    });
    // After that, nothing is new.
    assert!(new_since(&n, &next).is_empty());
}

fn with_tab(kind: TabKind, path: Option<&str>) -> AppState {
    let mut s = initial_state(true);
    s.tabs = vec![Tab {
        id: "t".to_owned(),
        name: "t".to_owned(),
        kind,
        path: path.map(str::to_owned),
        repo_id: None,
    }];
    s.active = 0;
    s
}

#[test]
fn show_me_is_available_where_it_can_act() {
    let repo = with_tab(TabKind::Repo, Some("/r"));
    let folder = with_tab(TabKind::Folder, Some("/f"));
    let start = with_tab(TabKind::Start, None);
    let loading = with_tab(TabKind::Loading, Some("/r"));
    let imagination = with_tab(TabKind::Imagination, Some("/r"));
    let mut imagination_no_git = with_tab(TabKind::Imagination, Some("/f"));
    imagination_no_git.no_git.insert("/f".to_owned());
    let mut none = initial_state(true);
    none.tabs.clear();
    let states = [
        ("repo", &repo),
        ("folder", &folder),
        ("start", &start),
        ("loading", &loading),
        ("imagination", &imagination),
        ("imagination without git", &imagination_no_git),
        ("no tab", &none),
    ];
    let row =
        |action: ShowMe| -> Vec<bool> { states.iter().map(|(_, s)| action.available(s)).collect() };
    for always in [ShowMe::Shortcuts, ShowMe::Profile, ShowMe::AnalysisSettings] {
        assert!(row(always).into_iter().all(|a| a), "{always:?}");
    }
    assert_eq!(
        row(ShowMe::Imagination),
        [true, true, false, false, true, true, false]
    );
    assert_eq!(
        row(ShowMe::InitGit),
        [false, true, false, false, false, true, false]
    );
}

#[test]
fn kinds_and_actions_read_back_from_their_words() {
    for kind in NoteKind::ALL {
        assert_eq!(NoteKind::from_label(kind.label()), Some(kind));
    }
    assert_eq!(NoteKind::from_label("new"), None);
    assert_eq!(NoteKind::New.default_icon(), "auto_awesome");
    assert_eq!(NoteKind::Improved.default_icon(), "bolt");
    assert_eq!(NoteKind::Fixed.default_icon(), "check_circle");
    for action in ShowMe::ALL {
        assert_eq!(ShowMe::from_key(action.key()), Some(action));
    }
    assert_eq!(ShowMe::InitGit.key(), "init-git");
    assert_eq!(ShowMe::from_key("Shortcuts"), None);
    // Each button says where it goes, and no two say the same.
    let labels: HashSet<&str> = ShowMe::ALL.iter().map(|a| a.label()).collect();
    assert_eq!(labels.len(), ShowMe::ALL.len());
    assert!(!labels.contains("Show me"));
    assert_eq!(ShowMe::Shortcuts.label(), "See all shortcuts");
    for platform in NotePlatform::ALL {
        assert_eq!(NotePlatform::from_key(platform.key()), Some(platform));
    }
    assert_eq!(NotePlatform::from_key("macOS"), None);
}

/// A note with a `platform` setting is read with it, `for_os` keeps it only on that system, a
/// note for an unknown system is dropped, and the lint names the known ones.
#[test]
fn platform_notes_show_only_on_their_system() {
    let text = "## November 2026

### New: Everywhere
<!-- id: everywhere -->
On every system.

### New: Only on a Mac
<!-- id: mac-only; platform: macos -->
On macOS.

### Fixed: Somewhere else
<!-- id: elsewhere; platform: amiga -->
Nowhere.
";
    let n = parse_release_notes(text);
    assert_eq!(keys(&n), ["everywhere", "mac-only"]);
    assert_eq!(note(&n, "everywhere").platform, None);
    assert_eq!(note(&n, "mac-only").platform, Some(NotePlatform::Macos));
    assert_eq!(keys(&n.for_os("macos")), ["everywhere", "mac-only"]);
    assert_eq!(keys(&n.for_os("linux")), ["everywhere"]);
    assert_eq!(keys(&n.for_os("windows")), ["everywhere"]);
    // The update stays when it is left empty.
    let only_mac = parse_release_notes(
        "## November 2026\n### New: Mac\n<!-- id: mac-only; platform: macos -->\nOn macOS.\n",
    );
    let linux = only_mac.for_os("linux");
    assert_eq!(linux.updates.len(), 1);
    assert!(linux.is_empty());
    let problems: Vec<String> = lint_release_notes(text)
        .iter()
        .map(ToString::to_string)
        .collect();
    assert_eq!(
        problems,
        ["line 12: unknown platform \"amiga\" (use linux, macos, windows)"]
    );
}

#[test]
fn build_ids_use_the_commit_or_a_hash_of_the_notes() {
    let b = BuildInfo::new("0.0.0", Some("0123456789ab"), "anything");
    assert_eq!(b.id, "0.0.0+0123456789ab");
    assert_eq!(b.commit.as_deref(), Some("0123456789ab"));
    for commit in [None, Some(""), Some("  ")] {
        let b = BuildInfo::new("0.0.0", commit, "## x\n");
        assert_eq!(b.commit, None);
        assert_eq!(b.id, format!("0.0.0+rn{:016x}", fnv1a64(b"## x\n")));
    }
    assert_ne!(
        BuildInfo::new("0.0.0", None, "a").id,
        BuildInfo::new("0.0.0", None, "b").id
    );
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
