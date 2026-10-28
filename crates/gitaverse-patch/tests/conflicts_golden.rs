//! Port of `packages/domain/src/conflicts/conflicts.golden.test.ts` (ADR-0003 layer G):
//! conflicted files exactly as git wrote them for every marker style and for merges, rebases,
//! cherry-picks, stash applies, renames, criss-cross histories, CRLF, unicode, custom marker
//! sizes and missing final newlines, kept in `tests/golden/conflicts/git-2.43.0/` of this crate
//! (moved from the TypeScript package byte for byte).
//!
//! Each case checks the parsed model against `<case>.expected.json`, and three invariants against
//! the recorded bytes: render after parse is the identity, and resolving every chunk to ours
//! (theirs) gives what `git merge-file --ours` (`--theirs`) computed from the same index stages
//! (`<case>.ours.input`, `<case>.theirs.input`). The TypeScript suite recorded the corpus.

#![allow(
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "test code reads golden files, times runs and drives real git; the no-I/O rule \
              (clippy.toml) covers the library"
)]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;

use std::fs;
use std::path::PathBuf;

use gitaverse_patch::{
    ChunkSelector, ParseConflictsOptions, Resolve, SideLabelHints, assemble_result,
    parse_conflicts, render_conflicts, side_labels,
};
use gitaverse_test_support::golden::{
    DEFAULT_GIT_VERSION, assert_json_matches, golden_dir, read_json,
};
use support::corpus::{corpus, corpus_case};

fn corpus_dir() -> PathBuf {
    golden_dir(env!("CARGO_MANIFEST_DIR"), "conflicts").join(format!("git-{DEFAULT_GIT_VERSION}"))
}

fn read_text(name: &str) -> String {
    let path = corpus_dir().join(name);
    let bytes = fs::read(&path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()));
    String::from_utf8(bytes).expect("golden inputs are UTF-8")
}

/// Git always ends a side with a line ending inside a region, so a side whose file lacks the
/// final newline cannot be told apart in the conflicted text: the model's result then has one
/// (git's `merge-file --ours` knows better because it reads the side file itself).
fn with_final_eol(s: &str) -> String {
    if s.is_empty() || s.ends_with('\n') {
        s.to_owned()
    } else {
        format!("{s}\n")
    }
}

fn check_case(name: &str) {
    let c = corpus_case(name);
    let text = read_text(&format!("{name}.input"));
    let ours = read_text(&format!("{name}.ours.input"));
    let theirs = read_text(&format!("{name}.theirs.input"));
    let f = parse_conflicts(
        &text,
        Some(c.style),
        ParseConflictsOptions {
            marker_size: c.marker_size,
        },
    )
    .unwrap();
    assert!(f.chunk_count() > 0);
    assert_eq!(render_conflicts(&f), text);

    let all_ours = Resolve::take_ours(&f, ChunkSelector::All).unwrap();
    let all_theirs = Resolve::take_theirs(&f, ChunkSelector::All).unwrap();
    assert_eq!(assemble_result(&all_ours).unwrap(), with_final_eol(&ours));
    assert_eq!(
        assemble_result(&all_theirs).unwrap(),
        with_final_eol(&theirs)
    );

    let hints = SideLabelHints {
        paths: c.paths.clone().unwrap_or_default(),
        ..SideLabelHints::default()
    };
    let mut actual = serde_json::to_value(&f).unwrap();
    let object = actual.as_object_mut().unwrap();
    // The TS summary leaves out `chunks` (the same objects as the conflict segments).
    object.remove("chunks");
    object.insert(
        "sideLabels".into(),
        serde_json::to_value(side_labels(&f, &hints)).unwrap(),
    );
    let expected = read_json(&corpus_dir().join(format!("{name}.expected.json")));
    assert_json_matches(name, &actual, &expected);
}

#[test]
fn every_corpus_case_has_a_recorded_golden_and_every_golden_a_corpus_case() {
    let mut recorded: Vec<String> = fs::read_dir(corpus_dir())
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name().to_string_lossy().into_owned();
            name.strip_suffix(".expected.json").map(str::to_owned)
        })
        .collect();
    recorded.sort();
    let mut names: Vec<String> = corpus().into_iter().map(|c| c.name).collect();
    names.sort();
    assert_eq!(recorded, names);
}

macro_rules! golden_cases {
    ($($test:ident => $name:literal,)*) => {
        $(
            #[test]
            fn $test() {
                check_case($name);
            }
        )*
    };
}

golden_cases! {
    merge_basic => "merge-basic",
    merge_multi => "merge-multi",
    merge_crlf => "merge-crlf",
    merge_no_final_newline => "merge-no-final-newline",
    diff3_basic => "diff3-basic",
    diff3_multi => "diff3-multi",
    diff3_crlf => "diff3-crlf",
    diff3_no_final_newline => "diff3-no-final-newline",
    zdiff3_basic => "zdiff3-basic",
    zdiff3_multi => "zdiff3-multi",
    zdiff3_crlf => "zdiff3-crlf",
    zdiff3_no_final_newline => "zdiff3-no-final-newline",
    diff3_unicode => "diff3-unicode",
    diff3_delete_vs_modify_lines => "diff3-delete-vs-modify-lines",
    merge_marker_size_11 => "merge-marker-size-11",
    merge_marker_lookalikes => "merge-marker-lookalikes",
    diff3_criss_cross => "diff3-criss-cross",
    diff3_rename_labels => "diff3-rename-labels",
    diff3_rebase_labels => "diff3-rebase-labels",
    merge_cherry_pick_labels => "merge-cherry-pick-labels",
    merge_stash_labels => "merge-stash-labels",
    diff3_add_add => "diff3-add-add",
}
