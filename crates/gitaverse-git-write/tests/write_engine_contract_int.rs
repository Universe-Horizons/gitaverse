//! Binds the write contract suites to the git CLI write engine and real git, over the
//! git-fixtures scenario catalogue (ADR-0003 layers C + I; port of
//! `write-engine.contract.int.test.ts`). Every test builds its own isolated environment and
//! engine; the subjects of one test share them.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod support;
#[macro_use]
mod contracts;

use support::maker;

working_tree_contract!(
    #[ignore = "real-git"]
    working_tree,
    maker(|e| e.working_tree.clone())
);
commit_contract!(
    #[ignore = "real-git"]
    commit,
    maker(|e| e.commit.clone())
);
branch_contract!(
    #[ignore = "real-git"]
    branch,
    maker(|e| e.branch.clone())
);
tag_contract!(
    #[ignore = "real-git"]
    tag,
    maker(|e| e.tag.clone())
);
stash_contract!(
    #[ignore = "real-git"]
    stash,
    maker(|e| e.stash.clone())
);
reset_contract!(
    #[ignore = "real-git"]
    reset,
    maker(|e| e.reset.clone())
);
revert_contract!(
    #[ignore = "real-git"]
    revert,
    maker(|e| e.revert.clone())
);
ref_update_contract!(
    #[ignore = "real-git"]
    ref_update,
    maker(|e| e.ref_update.clone())
);
worktree_contract!(
    #[ignore = "real-git"]
    worktree,
    maker(|e| e.worktree.clone())
);
submodule_contract!(
    #[ignore = "real-git"]
    submodule,
    maker(|e| e.submodule.clone())
);
hooks_contract!(
    #[ignore = "real-git"]
    hooks,
    maker(|e| e.hooks.clone())
);
maintenance_contract!(
    #[ignore = "real-git"]
    maintenance,
    maker(|e| e.maintenance.clone())
);
