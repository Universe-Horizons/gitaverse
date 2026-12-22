//! Every port method of a recorded engine is recorded under its TS name and forwarded (TS
//! `recordEngine` wraps every method by reflection; Rust has one wrapper per port trait, so
//! each is checked). Write ports come from the scripted stubs of the `local` fixtures.

#![allow(clippy::unwrap_used, reason = "tests fail loudly")]

use std::path::Path;
use std::sync::Arc;

use futures_lite::StreamExt;
use gitaverse_application_testing::local::scripted_write;
use gitaverse_application_testing::{Recorder, record_engine};
use gitaverse_domain::{
    DiffOptions, Oid, RefName, RepoPath, RepoRelativePath, Revspec, UntrackedMode,
};
use gitaverse_kernel::CallOptions;
use gitaverse_ports::{
    ApplyPatchOptions, BlobReadOptions, BranchCreateOptions, BranchDeleteOptions,
    BranchRenameOptions, CheckoutOptions, CheckoutTarget, CleanOptions, CommitGraphWriteOptions,
    CommitOptions, CommitQuery, ConfigScope, ContainingRefKind, DiffSpec, ExpectedOld,
    FileHistoryOptions, GcOptions, GitEngine, GraphQuery, InitOptions, NoopDisposer, PathSelection,
    PathSides, ReadTreeOptions, RefEnrichField, RefListOptions, ResetMode, ResetOptions,
    RevertOptions, StashApplyOptions, StashApplyPathsOptions, StashPushOptions, StatusOptions,
    SubmoduleAddOptions, SubmoduleDeinitOptions, SubmoduleUpdateOptions, TagCreateOptions,
    UpdatableRef, UpstreamOptions, WorktreeAddOptions, WorktreeRemoveOptions, WriteTreeOptions,
};
use gitaverse_testing::read_model::{InMemoryReadModel, ScenarioBuilder, files};

fn names(rec: &Recorder) -> Vec<String> {
    rec.calls()
        .iter()
        .map(gitaverse_application_testing::RecordedCall::name)
        .collect()
}

#[test]
fn every_read_port_method_is_recorded_under_its_ts_name() {
    smol::block_on(async {
        let data = ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n")]))
            .build();
        let model = InMemoryReadModel::new(&data);
        let info = data.repo.clone();
        let rec = Arc::new(Recorder::default());
        let e = record_engine(GitEngine::new(model.engine(), Arc::new(NoopDisposer)), &rec);
        let o = CallOptions::default();
        let head = Revspec::parse("HEAD").unwrap();
        let oid = Oid::parse(&"a".repeat(40)).unwrap();
        let path = RepoRelativePath::parse("a.txt").unwrap();
        let main = RefName::parse("refs/heads/main").unwrap();
        let diff = DiffOptions::default();
        let _ = e.discovery.discover(Path::new("/repo"), &o).await;
        let _ = e.discovery.head(&info, &o).await;
        let _ = e.discovery.operation_state(&info, &o).await;
        let _ = e
            .discovery
            .init(Path::new("/new"), &InitOptions::default(), &o)
            .await;
        let _: Vec<_> = e
            .graph
            .stream(&info, &GraphQuery::default(), &o)
            .collect()
            .await;
        let _ = e.log.commit(&info, &oid, &o).await;
        let _ = e.log.commits(&info, std::slice::from_ref(&oid), &o).await;
        let _: Vec<_> = e
            .log
            .search(&info, &CommitQuery::default(), &o)
            .collect()
            .await;
        let _ = e.log.rev_parse(&info, &head, &o).await;
        let _ = e.log.merge_base(&info, &head, &head, &o).await;
        let _ = e.log.is_ancestor(&info, &head, &head, &o).await;
        let _ = e
            .log
            .containing_refs(&info, &oid, ContainingRefKind::Branch, &o)
            .await;
        let _ = e.log.count_unreferenced(&info, &oid, Some(&main), &o).await;
        let _ = e.refs.list(&info, &RefListOptions::default(), &o).await;
        let _ = e
            .refs
            .enrich(
                &info,
                std::slice::from_ref(&main),
                &[RefEnrichField::Annotation],
                &o,
            )
            .await;
        let _ = e.refs.stashes(&info, &o).await;
        let status = StatusOptions {
            untracked: UntrackedMode::No,
            ignored: false,
            paths: Vec::new(),
        };
        let _ = e.status.status(&info, &status, &o).await;
        let _ = e.diff.summary(&info, &DiffSpec::Head, &diff, &o).await;
        let _ = e.diff.file(&info, &DiffSpec::Head, &path, &diff, &o).await;
        let _: Vec<_> = e
            .diff
            .patch(&info, &DiffSpec::Head, &[], &diff, &o)
            .collect()
            .await;
        let _ = e
            .diff
            .combined_summary(&info, std::slice::from_ref(&oid), &diff, &o)
            .await;
        let _ = e
            .blob
            .read(&info, &head, &path, &BlobReadOptions::default(), &o)
            .await;
        let _ = e.blob.info(&info, &head, &path, &o).await;
        let _ = e.blob.ls_tree(&info, &head, None, &o).await;
        let _: Vec<_> = e
            .history
            .history(&info, &path, &FileHistoryOptions::default(), &o)
            .collect()
            .await;
        let _ = e.config.list(Some(&info), &o).await;
        let _ = e.config.get(&info, "user.name", &o).await;
        let _ = e
            .config
            .set(&info, "user.name", "x", ConfigScope::Local, &o)
            .await;
        let _ = e
            .config
            .unset(&info, "user.name", ConfigScope::Local, &o)
            .await;
        assert_eq!(
            names(&rec),
            [
                "discovery.discover",
                "discovery.head",
                "discovery.operationState",
                "discovery.init",
                "graph.stream",
                "log.commit",
                "log.commits",
                "log.search",
                "log.revParse",
                "log.mergeBase",
                "log.isAncestor",
                "log.containingRefs",
                "log.countUnreferenced",
                "refs.list",
                "refs.enrich",
                "refs.stashes",
                "status.status",
                "diff.summary",
                "diff.file",
                "diff.patch",
                "diff.combinedSummary",
                "blob.read",
                "blob.info",
                "blob.lsTree",
                "history.history",
                "config.list",
                "config.get",
                "config.set",
                "config.unset",
            ]
        );
        assert_eq!(rec.len(), 29);
    });
}

/// Rust addition (Architecture, ADR-0009): the recursive tree listing is recorded once (the
/// model's default walk calls its own `ls_tree`, not the recorder's) and forwarded.
#[test]
fn the_recursive_tree_listing_is_recorded_and_forwarded() {
    smol::block_on(async {
        let data = ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n"), ("d/b.txt", "b\n")]))
            .build();
        let model = InMemoryReadModel::new(&data);
        let info = data.repo.clone();
        let rec = Arc::new(Recorder::default());
        let e = record_engine(GitEngine::new(model.engine(), Arc::new(NoopDisposer)), &rec);
        let head = Revspec::parse("HEAD").unwrap();
        let listing = e
            .blob
            .ls_tree_recursive(&info, &head, Some(5), &CallOptions::default())
            .await
            .unwrap();
        let paths: Vec<&str> = listing.entries.iter().map(|x| x.path.as_str()).collect();
        assert_eq!(paths, ["a.txt", "d/b.txt"]);
        assert_eq!(names(&rec), ["blob.lsTreeRecursive"]);
    });
}

#[test]
fn every_write_port_method_is_recorded_under_its_ts_name_and_forwarded() {
    smol::block_on(async {
        let data = ScenarioBuilder::new()
            .commit("a", files(&[("a.txt", "a\n")]))
            .build();
        let model = InMemoryReadModel::new(&data);
        let info = data.repo.clone();
        let write = scripted_write();
        let rec = Arc::new(Recorder::default());
        let e = record_engine(
            GitEngine::new(model.engine(), Arc::new(NoopDisposer)).with_write(write.engine()),
            &rec,
        );
        let o = CallOptions::default();
        let head = Revspec::parse("HEAD").unwrap();
        let oid = Oid::parse(&"a".repeat(40)).unwrap();
        let rel = RepoRelativePath::parse("a.txt").unwrap();
        let main = RefName::parse("refs/heads/main").unwrap();
        let wt = RepoPath::parse("/wt").unwrap();
        let ref_main = UpdatableRef::from(main.clone());
        let (wtp, cmp, brp, tgp, stp) = (
            e.working_tree.clone().unwrap(),
            e.commit.clone().unwrap(),
            e.branch.clone().unwrap(),
            e.tag.clone().unwrap(),
            e.stash.clone().unwrap(),
        );
        let _ = wtp.stage(&info, &PathSelection::All, &o).await;
        let _ = wtp.unstage(&info, &PathSelection::All, &o).await;
        let _ = wtp
            .apply_patch(&info, "", &ApplyPatchOptions::default(), &o)
            .await;
        let _ = wtp.discard(&info, &[], &PathSides::default(), &o).await;
        let _ = wtp.clean(&info, None, &CleanOptions::default(), &o).await;
        let _ = wtp
            .restore(&info, &head, &[], &PathSides::default(), &o)
            .await;
        let _ = wtp.remove_from_index(&info, &[], &o).await;
        let _ = cmp.commit(&info, &CommitOptions::default(), &o).await;
        let _ = cmp.verify(&info, &oid, &o).await;
        let create = BranchCreateOptions {
            name: main.clone(),
            start_point: None,
            checkout: false,
            track: None,
            force: false,
        };
        let _ = brp.create(&info, &create, &o).await;
        let delete = BranchDeleteOptions {
            name: main.clone(),
            force: false,
        };
        let _ = brp.delete(&info, &delete, &o).await;
        let rename = BranchRenameOptions {
            from: main.clone(),
            to: main.clone(),
            force: false,
        };
        let _ = brp.rename(&info, &rename, &o).await;
        let checkout = CheckoutOptions {
            target: CheckoutTarget::Ref(main.clone()),
            create_branch: None,
            detach: false,
            force: false,
            merge: false,
        };
        let _ = brp.checkout(&info, &checkout, &o).await;
        let upstream = UpstreamOptions {
            branch: main.clone(),
            upstream: None,
        };
        let _ = brp.set_upstream(&info, &upstream, &o).await;
        let tag = TagCreateOptions {
            name: RefName::parse("refs/tags/v1").unwrap(),
            target: None,
            message: None,
            sign: gitaverse_ports::SignMode::default(),
            force: false,
        };
        let _ = tgp.create(&info, &tag, &o).await;
        let _ = tgp.delete(&info, &main, &o).await;
        let _ = stp.push(&info, &StashPushOptions::default(), &o).await;
        let _ = stp.apply(&info, 0, &StashApplyOptions::default(), &o).await;
        let _ = stp.pop(&info, 0, &StashApplyOptions::default(), &o).await;
        let _ = gitaverse_ports::StashPort::drop(&*stp, &info, 0, &o).await;
        let _ = stp
            .apply_paths(&info, 0, &[], &StashApplyPathsOptions::default(), &o)
            .await;
        let _ = stp.rename(&info, 0, "m", &o).await;
        let _ = stp.create(&info, None, &o).await;
        let _ = stp.store(&info, &oid, "m", &o).await;
        let reset = ResetOptions {
            target: head.clone(),
            mode: ResetMode::Mixed,
            paths: Vec::new(),
        };
        let _ = e.reset.clone().unwrap().reset(&info, &reset, &o).await;
        let _ = e
            .revert
            .clone()
            .unwrap()
            .revert(&info, &RevertOptions::default(), &o)
            .await;
        let rup = e.ref_update.clone().unwrap();
        let _ = rup
            .update(&info, &ref_main, &oid, &ExpectedOld::default(), "r", &o)
            .await;
        let _ = rup.delete(&info, &main, None, &o).await;
        let _ = rup.symbolic_update(&info, &ref_main, &main, &o).await;
        let _ = rup
            .write_tree(&info, &WriteTreeOptions::default(), &o)
            .await;
        let _ = rup
            .read_tree(&info, &head, &ReadTreeOptions::default(), &o)
            .await;
        let _ = rup.commit_tree(&info, &oid, &[], "m", &o).await;
        let _ = rup.mktree(&info, &[], &o).await;
        let _ = rup.hash_object(&info, b"x", &o).await;
        let _ = rup.update_index_refresh(&info, &o).await;
        let wtr = e.worktree.clone().unwrap();
        let _ = wtr.list(&info, &o).await;
        let _ = wtr
            .add(&info, &WorktreeAddOptions::new(wt.clone()), &o)
            .await;
        let _ = wtr
            .remove(&info, &wt, &WorktreeRemoveOptions::default(), &o)
            .await;
        let _ = wtr.lock(&info, &wt, None, &o).await;
        let _ = wtr.unlock(&info, &wt, &o).await;
        let _ = wtr.prune(&info, &o).await;
        let sub = e.submodule.clone().unwrap();
        let _ = sub.list(&info, &o).await;
        let add = SubmoduleAddOptions {
            url: "../lib".to_owned(),
            path: rel.clone(),
            name: None,
            branch: None,
        };
        let _ = sub.add(&info, &add, &o).await;
        let _ = sub.init(&info, None, &o).await;
        let _ = sub
            .update(&info, &SubmoduleUpdateOptions::default(), &o)
            .await;
        let _ = sub
            .deinit(&info, &rel, &SubmoduleDeinitOptions::default(), &o)
            .await;
        let _ = sub.remove(&info, &rel, &o).await;
        let hooks = e.hooks.clone().unwrap();
        let _ = hooks.list(&info, &o).await;
        let _ = hooks.hooks_path(&info, &o).await;
        let _ = hooks.set_enabled(&info, "pre-commit", false, &o).await;
        let maint = e.maintenance.clone().unwrap();
        let _ = maint
            .write_commit_graph(&info, &CommitGraphWriteOptions::default(), &o)
            .await;
        let _ = maint.has_commit_graph(&info, &o).await;
        let _ = maint.gc(&info, &GcOptions::default(), &o).await;
        let recorded = names(&rec);
        assert_eq!(recorded.len(), 53, "{recorded:?}");
        for expected in [
            "workingTree.stage",
            "workingTree.applyPatch",
            "workingTree.removeFromIndex",
            "commit.verify",
            "branch.setUpstream",
            "tag.delete",
            "stash.drop",
            "stash.applyPaths",
            "reset.reset",
            "revert.revert",
            "refUpdate.update",
            "refUpdate.symbolicUpdate",
            "refUpdate.updateIndexRefresh",
            "worktree.prune",
            "submodule.deinit",
            "hooks.hooksPath",
            "hooks.setEnabled",
            "maintenance.writeCommitGraph",
            "maintenance.hasCommitGraph",
            "maintenance.gc",
        ] {
            assert!(recorded.iter().any(|n| n == expected), "{expected}");
        }
        // Every call reached the scripted stubs.
        let forwarded: usize = write.all().iter().map(|p| p.calls().len()).sum();
        assert_eq!(forwarded, 53);
        // Write arguments are recorded as their Debug text.
        let stage = rec.calls_of("workingTree.stage");
        assert_eq!(stage[0].args, [serde_json::Value::String("All".to_owned())]);
    });
}
