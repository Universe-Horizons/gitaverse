//! Rust addition: a drawing's history over real git (Imagination's History panel and the diff
//! pane's pictures). A temporary repository commits several versions of a drawing, moves its
//! folder into an idea, and restores an old version as an uncommitted change; the service
//! lists the history across the rename, reads every version back, reports the restored file as
//! uncommitted and gives both sides of its diff.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "real-git integration tests: assertions, fixture repositories on disk"
)]

mod support;

use gitaverse_git_fixtures::{IsolatedGitEnv, Repo, ScenarioName};
use gitaverse_ui_model::imagination::{BridgeImaginationGit, ImaginationGit};
use gitaverse_ui_model::{DiffTarget, GitBridge};
use gitaverse_ui_repo::{NoWindow, RepoBridge};
use support::{boot, eventually, o, ok, path_of, run, scenario};

const OLD: &str = ".imagination/Sketch/drawing.json";
const NEW: &str = ".imagination/Idea/Sketch/drawing.json";

fn version(n: u32) -> String {
    format!(
        "{{\n  \"format\": \"gitaverse-imagination-drawing\",\n  \"version\": 1,\n  \"revision\": {n}\n}}\n"
    )
}

fn commit(repo: &Repo, msg: &str) {
    repo.git(&["add", "-A", ".imagination"]).unwrap();
    repo.git(&["commit", "-q", "-m", msg]).unwrap();
}

fn head(repo: &Repo) -> String {
    String::from_utf8(repo.git(&["rev-parse", "HEAD"]).unwrap().stdout)
        .unwrap()
        .trim()
        .to_owned()
}

#[test]
fn a_drawing_history_follows_renames_and_restores_as_an_uncommitted_change() {
    let iso = IsolatedGitEnv::new();
    let repo = scenario(&iso, ScenarioName::Basic);
    repo.write_file(OLD, version(1)).unwrap();
    repo.write_file(".imagination/Sketch/preview.png", b"\x89PNG one")
        .unwrap();
    commit(&repo, "Sketch the lanes");
    let c1 = head(&repo);
    repo.write_file(OLD, version(2)).unwrap();
    commit(&repo, "Add the stars");
    let c2 = head(&repo);
    repo.write_file("README.md", "unrelated\n").unwrap();
    repo.git(&["commit", "-q", "-am", "Unrelated"]).unwrap();
    repo.write_file(".imagination/Idea/idea.json", "{}\n")
        .unwrap();
    repo.git(&["mv", ".imagination/Sketch", ".imagination/Idea/Sketch"])
        .unwrap();
    commit(&repo, "Move the sketch into an idea");
    let c3 = head(&repo);
    repo.write_file(NEW, version(3)).unwrap();
    repo.write_file(".imagination/Idea/Sketch/preview.png", b"\x89PNG three")
        .unwrap();
    commit(&repo, "Brighter stars");
    let c4 = head(&repo);
    let root = path_of(&repo);

    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let bridge =
            RepoBridge::with_client(b.service.client().clone(), std::sync::Arc::new(NoWindow));
        let git = BridgeImaginationGit::new(std::sync::Arc::new(bridge.clone()), root.clone());

        // The history: newest first, across the move, each with the path it had.
        let history = git.history(NEW.to_owned()).await.unwrap();
        let got: Vec<(&str, &str, &str)> = history
            .iter()
            .map(|c| (c.oid.as_str(), c.path.as_str(), c.summary.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                (c4.as_str(), NEW, "Brighter stars"),
                (c3.as_str(), NEW, "Move the sketch into an idea"),
                (c2.as_str(), OLD, "Add the stars"),
                (c1.as_str(), OLD, "Sketch the lanes"),
            ]
        );
        assert!(
            history
                .iter()
                .all(|c| !c.author.is_empty() && c.time_ms > 0)
        );
        let limited = ok(bridge
            .path_history(root.clone(), NEW.to_owned(), 2, o())
            .await);
        assert_eq!(limited.len(), 2);

        // Every version reads back; a path a commit does not have is `None`.
        for (oid, path, n) in [(&c1, OLD, 1), (&c2, OLD, 2), (&c3, NEW, 2), (&c4, NEW, 3)] {
            let bytes = git.read_at(oid.clone(), path.to_owned()).await.unwrap();
            assert_eq!(
                bytes.as_deref(),
                Some(version(n).as_bytes()),
                "{oid} {path}"
            );
        }
        assert_eq!(git.read_at(c1.clone(), NEW.to_owned()).await.unwrap(), None);

        // Nothing uncommitted yet.
        assert!(
            git.uncommitted(".imagination/".to_owned())
                .await
                .unwrap()
                .is_empty()
        );

        // Restore the first version: an ordinary change of the working copy.
        let first = git
            .read_at(c1.clone(), OLD.to_owned())
            .await
            .unwrap()
            .unwrap();
        repo.write_file(NEW, &first).unwrap();
        let git_ref = &git;
        eventually(|| async move {
            git_ref
                .uncommitted(".imagination/".to_owned())
                .await
                .unwrap()
                .contains(&NEW.to_owned())
        })
        .await;
        // Other paths are not reported under the prefix.
        assert!(
            !git.uncommitted(".imagination/".to_owned())
                .await
                .unwrap()
                .iter()
                .any(|p| p == "README.md")
        );

        // The diff pane's sides: HEAD against the restored file on disk.
        let snap = ok(b.service.open(&root, &o()).await);
        let wip = ok(bridge
            .file_versions(
                snap.repo_id.clone(),
                DiffTarget::Unstaged,
                NEW.to_owned(),
                o(),
            )
            .await);
        assert_eq!(wip.before.as_deref(), Some(version(3).as_bytes()));
        assert_eq!(wip.after.as_deref(), Some(version(1).as_bytes()));
        // A commit against its first parent, through the move (the parent had the old path).
        let moved = ok(bridge
            .file_versions(
                snap.repo_id.clone(),
                DiffTarget::Commit { oid: c3.clone() },
                NEW.to_owned(),
                o(),
            )
            .await);
        assert_eq!(moved.before.as_deref(), Some(version(2).as_bytes()));
        assert_eq!(moved.after.as_deref(), Some(version(2).as_bytes()));
        // A binary preview comes back as bytes, not as a note.
        let png = ok(bridge
            .file_versions(
                snap.repo_id.clone(),
                DiffTarget::Commit { oid: c4.clone() },
                ".imagination/Idea/Sketch/preview.png".to_owned(),
                o(),
            )
            .await);
        assert_eq!(png.after.as_deref(), Some(&b"\x89PNG three"[..]));
        // The first commit has the drawing added: nothing before it.
        let added = ok(bridge
            .file_versions(
                snap.repo_id.clone(),
                DiffTarget::Commit { oid: c1.clone() },
                OLD.to_owned(),
                o(),
            )
            .await);
        assert_eq!(added.before, None);

        // Committing the restore makes it the newest entry of the history.
        repo.git(&["commit", "-q", "-am", "Restore the first sketch"])
            .unwrap();
        let again = git.history(NEW.to_owned()).await.unwrap();
        assert_eq!(again.len(), 5);
        assert_eq!(again[0].summary, "Restore the first sketch");
        b.dispose().await;
    });
}

#[test]
fn history_calls_refuse_a_relative_path() {
    let iso = IsolatedGitEnv::new();
    run(|spawn| async move {
        let b = boot(&iso, &spawn).await;
        let e = b
            .service
            .path_history("relative", NEW, 10, &o())
            .await
            .unwrap_err();
        assert_eq!(e.code, "InvalidArgument");
        b.dispose().await;
    });
}
