//! The line counts of the changed-files tree (Rust addition, board A of the change map) against
//! the real core and real git, in an isolated environment: a commit's files with a rename, a
//! binary file, a deletion and an addition; the staged and unstaged files; untracked files
//! counted from disk within their caps.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use std::sync::Arc;

use gitaverse_change_map::LayerMap;
use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_ui_model::composition::{Split, compose};
use gitaverse_ui_model::{FileArea, FileStat, FileStatus};
use gitaverse_ui_repo::{MAX_UNTRACKED_BYTES, MAX_UNTRACKED_COUNTED};
use support::{boot, eventually, o, ok, path_of, run, scenario, sleep};

fn git(repo: &Repo, args: &[&str]) -> String {
    String::from_utf8_lossy(&repo.git(args).unwrap().stdout)
        .trim()
        .to_owned()
}

/// Ten numbered lines, the first `changed` of them edited.
fn lines(changed: usize) -> String {
    (0..10)
        .map(|i| {
            if i < changed {
                format!("edited line number {i} of the file\n")
            } else {
                format!("original line number {i} of the file\n")
            }
        })
        .collect()
}

fn by_path<'a>(stats: &'a [FileStat], path: &str) -> &'a FileStat {
    stats
        .iter()
        .find(|f| &*f.path == path)
        .unwrap_or_else(|| panic!("{path} in {stats:?}"))
}

#[test]
fn a_commits_files_keep_their_rename_binary_and_line_counts() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    repo.write_file("crates/demo-ui-x/src/old.rs", lines(0))
        .unwrap();
    repo.write_file("gone.txt", "bye\nbye\n").unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "setup"]);
    git(
        &repo,
        &[
            "mv",
            "crates/demo-ui-x/src/old.rs",
            "crates/demo-ui-x/src/new.rs",
        ],
    );
    repo.write_file("crates/demo-ui-x/src/new.rs", lines(3))
        .unwrap();
    repo.write_file("logo.bin", [0_u8, 159, 146, 150, 0, 1, 2])
        .unwrap();
    repo.delete_file("gone.txt").unwrap();
    repo.write_file("docs/added.md", "one\ntwo\nthree\n")
        .unwrap();
    git(&repo, &["add", "-A"]);
    git(&repo, &["commit", "-q", "-m", "change"]);
    let head = git(&repo, &["rev-parse", "HEAD"]);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        let d = ok(b.service.details(&snap.repo_id, &head, &o()).await);
        let stats = &d.stats;
        assert_eq!(stats.len(), 4, "{stats:?}");
        let renamed = by_path(stats, "crates/demo-ui-x/src/new.rs");
        assert_eq!(renamed.status, FileStatus::Renamed);
        assert_eq!(
            renamed.orig_path.as_deref(),
            Some("crates/demo-ui-x/src/old.rs")
        );
        assert_eq!(renamed.similarity, Some(70));
        assert_eq!((renamed.add, renamed.del), (3, 3));
        let binary = by_path(stats, "logo.bin");
        assert!(binary.binary && !binary.uncounted);
        assert_eq!(binary.status, FileStatus::Added);
        let gone = by_path(stats, "gone.txt");
        assert_eq!(
            (gone.status, gone.add, gone.del),
            (FileStatus::Deleted, 0, 2)
        );
        let added = by_path(stats, "docs/added.md");
        assert_eq!((added.status, added.add), (FileStatus::Added, 3));
        // The bar's segments add up to the commit's added lines.
        let bar = compose(stats, &LayerMap::default_rules(), Split::Layer);
        let total: u32 = bar.segments.iter().map(|s| s.add).sum();
        assert_eq!(u64::from(total), d.churn.add);
        assert_eq!(bar.total_add, 6);
        let layers: Vec<&str> = bar.segments.iter().map(|s| &*s.label).collect();
        assert_eq!(layers, ["UI", "Docs", "Other"]);
        b.dispose().await;
    });
}

#[test]
fn staged_unstaged_and_untracked_files_are_counted_within_their_caps() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        sleep(500).await;
        repo.write_file("staged.txt", "a\nb\n").unwrap();
        git(&repo, &["add", "staged.txt"]);
        repo.write_file("notes.txt", "one\ntwo\nthree").unwrap();
        let big = "x".repeat(usize::try_from(MAX_UNTRACKED_BYTES).unwrap() + 10);
        repo.write_file("big.log", big).unwrap();
        let (service, id) = (&b.service, &snap.repo_id);
        eventually(|| async move {
            ok(service.wip_stats(id, FileArea::Unstaged, &o()).await).len() == 2
        })
        .await;
        let staged = ok(b.service.wip_stats(id, FileArea::Staged, &o()).await);
        assert_eq!(staged.len(), 1);
        let s = by_path(&staged, "staged.txt");
        assert_eq!(
            (s.status, s.add, s.del, s.untracked),
            (FileStatus::Added, 2, 0, false)
        );
        let unstaged = ok(b.service.wip_stats(id, FileArea::Unstaged, &o()).await);
        let notes = by_path(&unstaged, "notes.txt");
        assert!(notes.untracked && !notes.uncounted);
        assert_eq!(notes.add, 3);
        let big = by_path(&unstaged, "big.log");
        assert!(big.untracked && big.uncounted);
        // Unchanged files are not read again (the file over the cap neither).
        let reads = b.service.untracked_reads();
        let again = ok(b.service.wip_stats(id, FileArea::Unstaged, &o()).await);
        assert_eq!(again, unstaged);
        assert_eq!(b.service.untracked_reads(), reads);
        // An edited file is read again.
        repo.write_file("notes.txt", "one\ntwo\nthree\nfour\n")
            .unwrap();
        let (service, id) = (&b.service, &snap.repo_id);
        eventually(|| async move {
            let u = ok(service.wip_stats(id, FileArea::Unstaged, &o()).await);
            by_path(&u, "notes.txt").add == 4
        })
        .await;
        b.dispose().await;
    });
}

#[test]
fn a_file_with_conflicts_is_marked_and_only_on_the_unstaged_side() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Conflict);
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        assert_eq!(snap.conflicted, ["conflict.txt"]);
        let id = &snap.repo_id;
        let unstaged = ok(b.service.wip_stats(id, FileArea::Unstaged, &o()).await);
        assert_eq!(unstaged.len(), 1, "{unstaged:?}");
        let file = by_path(&unstaged, "conflict.txt");
        // Its new lines are the three markers and the line of "theirs".
        assert_eq!((file.status, file.add), (FileStatus::Copied, 4));
        let staged = ok(b.service.wip_stats(id, FileArea::Staged, &o()).await);
        assert!(!staged.iter().any(|f| &*f.path == "conflict.txt"));
        b.dispose().await;
    });
}

#[test]
fn untracked_files_past_the_count_cap_are_reported_as_not_counted() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    for i in 0..=MAX_UNTRACKED_COUNTED {
        repo.write_file(&format!("many/f{i:04}.txt"), "x\n")
            .unwrap();
    }
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let snap = ok(b.service.open(&path_of(&repo), &o()).await);
        let unstaged = ok(b
            .service
            .wip_stats(&snap.repo_id, FileArea::Unstaged, &o())
            .await);
        let unstaged: Arc<[FileStat]> = unstaged;
        assert_eq!(unstaged.len(), MAX_UNTRACKED_COUNTED + 1);
        let counted = unstaged.iter().filter(|f| !f.uncounted).count();
        assert_eq!(counted, MAX_UNTRACKED_COUNTED);
        assert!(unstaged.iter().all(|f| f.untracked));
        assert_eq!(
            unstaged
                .iter()
                .filter(|f| !f.uncounted)
                .map(|f| f.add)
                .sum::<u32>(),
            u32::try_from(MAX_UNTRACKED_COUNTED).unwrap()
        );
        b.dispose().await;
    });
}
