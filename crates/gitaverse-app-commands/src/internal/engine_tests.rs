//! Rust-only tests of the Null write ports: every method of every port answers
//! `Err(Unsupported)` with details `{ port, method }` naming the TS engine member and method
//! (TS builds the Null object with a `Proxy`, so `internal.test.ts` samples one method; here each
//! method is written out, so each is checked).

#![allow(
    clippy::many_single_char_names,
    reason = "one short binding per port under test"
)]

use futures_lite::future::block_on;
use gitaverse_domain::{ObjectFormat, RepoId, TreeEntryType};
use gitaverse_kernel::DetailValue;
use gitaverse_ports::{ResetMode, SignMode};

use super::*;

fn info() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("x").unwrap(),
        worktree: Some(RepoPath::parse("/w").unwrap()),
        git_dir: RepoPath::parse("/w/.git").unwrap(),
        common_dir: RepoPath::parse("/w/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn oid() -> Oid {
    Oid::parse(&"a".repeat(40)).unwrap()
}

fn name() -> RefName {
    RefName::parse("refs/heads/main").unwrap()
}

fn rev() -> Revspec {
    Revspec::parse("HEAD").unwrap()
}

fn rel() -> RepoRelativePath {
    RepoRelativePath::parse("a.txt").unwrap()
}

/// Asserts that `fut` fails with `Unsupported` and details `{ port, method }`.
fn check<T: fmt::Debug>(fut: BoxFuture<'_, Result<T>>, port: &str, method: &str) {
    let e = block_on(fut).expect_err(method);
    assert_eq!(e.code(), ErrorCode::Unsupported, "{port}.{method}");
    assert_eq!(e.message().key, "commands.portUnsupported");
    assert_eq!(
        e.details().get("port").and_then(DetailValue::as_str),
        Some(port)
    );
    assert_eq!(
        e.details().get("method").and_then(DetailValue::as_str),
        Some(method)
    );
}

fn port<T: ?Sized>(name: &'static str) -> Arc<T>
where
    UnsupportedPort: IntoPort<T>,
{
    UnsupportedPort(name).into_port()
}

#[test]
fn every_working_tree_and_commit_method_answers_unsupported() {
    let (i, o) = (info(), o());
    let specs = [Pathspec::new("a.txt")];
    let p: Arc<dyn WorkingTreePort> = port("workingTree");
    check(p.stage(&i, &PathSelection::All, &o), "workingTree", "stage");
    check(
        p.unstage(&i, &PathSelection::All, &o),
        "workingTree",
        "unstage",
    );
    check(
        p.apply_patch(&i, "", &ApplyPatchOptions::default(), &o),
        "workingTree",
        "applyPatch",
    );
    check(
        p.discard(&i, &specs, &PathSides::default(), &o),
        "workingTree",
        "discard",
    );
    check(
        p.clean(&i, None, &CleanOptions::default(), &o),
        "workingTree",
        "clean",
    );
    check(
        p.restore(&i, &rev(), &specs, &PathSides::default(), &o),
        "workingTree",
        "restore",
    );
    check(
        p.remove_from_index(&i, &specs, &o),
        "workingTree",
        "removeFromIndex",
    );

    let c: Arc<dyn CommitPort> = port("commit");
    check(
        c.commit(&i, &CommitOptions::default(), &o),
        "commit",
        "commit",
    );
    check(c.verify(&i, &oid(), &o), "commit", "verify");
}

#[test]
fn every_branch_tag_stash_reset_and_revert_method_answers_unsupported() {
    let (i, o) = (info(), o());
    let b: Arc<dyn BranchPort> = port("branch");
    check(
        b.create(
            &i,
            &BranchCreateOptions {
                name: name(),
                start_point: None,
                checkout: false,
                track: None,
                force: false,
            },
            &o,
        ),
        "branch",
        "create",
    );
    check(
        b.delete(
            &i,
            &BranchDeleteOptions {
                name: name(),
                force: false,
            },
            &o,
        ),
        "branch",
        "delete",
    );
    check(
        b.rename(
            &i,
            &BranchRenameOptions {
                from: name(),
                to: name(),
                force: false,
            },
            &o,
        ),
        "branch",
        "rename",
    );
    check(
        b.checkout(
            &i,
            &CheckoutOptions {
                target: gitaverse_ports::CheckoutTarget::Ref(name()),
                create_branch: None,
                detach: false,
                force: false,
                merge: false,
            },
            &o,
        ),
        "branch",
        "checkout",
    );
    check(
        b.set_upstream(
            &i,
            &UpstreamOptions {
                branch: name(),
                upstream: None,
            },
            &o,
        ),
        "branch",
        "setUpstream",
    );

    let t: Arc<dyn TagPort> = port("tag");
    check(
        t.create(
            &i,
            &TagCreateOptions {
                name: name(),
                target: None,
                message: None,
                sign: SignMode::Default,
                force: false,
            },
            &o,
        ),
        "tag",
        "create",
    );
    check(t.delete(&i, &name(), &o), "tag", "delete");

    let s: Arc<dyn StashPort> = port("stash");
    let specs = [Pathspec::new("a.txt")];
    check(
        s.push(&i, &StashPushOptions::default(), &o),
        "stash",
        "push",
    );
    check(
        s.apply(&i, 0, &StashApplyOptions::default(), &o),
        "stash",
        "apply",
    );
    check(
        s.pop(&i, 0, &StashApplyOptions::default(), &o),
        "stash",
        "pop",
    );
    check(StashPort::drop(&*s, &i, 0, &o), "stash", "drop");
    check(
        s.apply_paths(&i, 0, &specs, &StashApplyPathsOptions::default(), &o),
        "stash",
        "applyPaths",
    );
    check(s.rename(&i, 0, "m", &o), "stash", "rename");
    check(s.create(&i, None, &o), "stash", "create");
    check(s.store(&i, &oid(), "m", &o), "stash", "store");

    let r: Arc<dyn ResetPort> = port("reset");
    check(
        r.reset(
            &i,
            &ResetOptions {
                target: rev(),
                mode: ResetMode::Mixed,
                paths: Vec::new(),
            },
            &o,
        ),
        "reset",
        "reset",
    );
    let v: Arc<dyn RevertPort> = port("revert");
    check(
        v.revert(&i, &RevertOptions::default(), &o),
        "revert",
        "revert",
    );
}

#[test]
fn every_ref_update_method_answers_unsupported() {
    let (i, o) = (info(), o());
    let p: Arc<dyn RefUpdatePort> = port("refUpdate");
    check(
        p.update(
            &i,
            &UpdatableRef::Head,
            &oid(),
            &ExpectedOld::default(),
            "m",
            &o,
        ),
        "refUpdate",
        "update",
    );
    check(p.delete(&i, &name(), None, &o), "refUpdate", "delete");
    check(
        p.symbolic_update(&i, &UpdatableRef::Head, &name(), &o),
        "refUpdate",
        "symbolicUpdate",
    );
    check(
        p.write_tree(&i, &WriteTreeOptions::default(), &o),
        "refUpdate",
        "writeTree",
    );
    check(
        p.read_tree(&i, &rev(), &ReadTreeOptions::default(), &o),
        "refUpdate",
        "readTree",
    );
    check(
        p.commit_tree(&i, &oid(), &[], "m", &o),
        "refUpdate",
        "commitTree",
    );
    let entries = [TreeEntry {
        path: rel(),
        mode: "100644".to_owned(),
        entry_type: TreeEntryType::Blob,
        oid: oid(),
        size: None,
    }];
    check(p.mktree(&i, &entries, &o), "refUpdate", "mktree");
    check(p.hash_object(&i, b"x", &o), "refUpdate", "hashObject");
    check(
        p.update_index_refresh(&i, &o),
        "refUpdate",
        "updateIndexRefresh",
    );
}

#[test]
fn every_worktree_submodule_hooks_and_maintenance_method_answers_unsupported() {
    let (i, o) = (info(), o());
    let path = RepoPath::parse("/w2").unwrap();
    let w: Arc<dyn WorktreePort> = port("worktree");
    check(w.list(&i, &o), "worktree", "list");
    check(
        w.add(
            &i,
            &WorktreeAddOptions {
                path: path.clone(),
                branch: None,
                new_branch: None,
                commitish: None,
                detach: false,
                force: false,
                track: None,
            },
            &o,
        ),
        "worktree",
        "add",
    );
    check(
        w.remove(&i, &path, &WorktreeRemoveOptions::default(), &o),
        "worktree",
        "remove",
    );
    check(w.lock(&i, &path, None, &o), "worktree", "lock");
    check(w.unlock(&i, &path, &o), "worktree", "unlock");
    check(w.prune(&i, &o), "worktree", "prune");

    let s: Arc<dyn SubmodulePort> = port("submodule");
    check(s.list(&i, &o), "submodule", "list");
    check(
        s.add(
            &i,
            &SubmoduleAddOptions {
                url: "u".to_owned(),
                path: rel(),
                name: None,
                branch: None,
            },
            &o,
        ),
        "submodule",
        "add",
    );
    check(s.init(&i, None, &o), "submodule", "init");
    check(
        s.update(&i, &SubmoduleUpdateOptions::default(), &o),
        "submodule",
        "update",
    );
    check(
        s.deinit(&i, &rel(), &SubmoduleDeinitOptions::default(), &o),
        "submodule",
        "deinit",
    );
    check(s.remove(&i, &rel(), &o), "submodule", "remove");

    let h: Arc<dyn HooksPort> = port("hooks");
    check(h.list(&i, &o), "hooks", "list");
    check(h.hooks_path(&i, &o), "hooks", "hooksPath");
    check(
        h.set_enabled(&i, "pre-commit", true, &o),
        "hooks",
        "setEnabled",
    );

    let m: Arc<dyn MaintenancePort> = port("maintenance");
    check(
        m.write_commit_graph(&i, &CommitGraphWriteOptions::default(), &o),
        "maintenance",
        "writeCommitGraph",
    );
    check(m.has_commit_graph(&i, &o), "maintenance", "hasCommitGraph");
    check(m.gc(&i, &GcOptions::default(), &o), "maintenance", "gc");
}
