//! The window chrome and side panels on a real repository behind the fake bridge: the cases
//! of `apps/desktop/src/AppReal.test.tsx` this crate owns (named after their `it(...)` text),
//! then checks of what the panels show for a real repository.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::{click, settle, shop, shown};
use gitaverse_ui_model::test_support::{oid, snapshot};
use gitaverse_ui_model::{
    CheckoutPolicy, OperationKind, PathSet, RepoOp, RepoOperation, RepoSnapshot, Selection,
};
use gpui::TestAppContext;

fn in_merge() -> RepoSnapshot {
    RepoSnapshot {
        operation: RepoOperation {
            kind: OperationKind::Merge,
            current: None,
            total: None,
            onto: None,
        },
        conflicted: vec!["src/cart.ts".to_owned()],
        ..snapshot()
    }
}

// ------------------------------------------------------------------ AppReal.test.tsx

#[gpui::test]
fn staging_a_file_goes_to_the_core(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, None);
    click(window, "icon-button-stage-src/cart.ts");
    settle(window, &f);
    assert_eq!(
        f.bridge().ops(),
        [RepoOp::Stage {
            paths: PathSet::Paths(vec!["src/cart.ts".to_owned()])
        }]
    );
}

#[gpui::test]
fn selecting_a_commit_shows_its_loaded_details_and_signature(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, None);
    // The star of "Fix totals" (gitaverse-ui-graph) selects the commit.
    f.store.select(&oid(4));
    settle(window, &f);
    assert!(shown(window, "commit-body:Body text"));
    assert!(shown(window, "verified"));
    assert!(shown(window, &format!("copy-sha:{}", &oid(4)[..7])));
    assert!(shown(window, "Co-author: Kenji Mori"));
}

#[gpui::test]
fn a_real_repository_in_a_merge_shows_the_operation_banner(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, Some(in_merge()));
    assert!(shown(
        window,
        "banner-detail:1 conflicted file: resolve in your editor, then stage it"
    ));
    assert!(shown(window, "button-banner-continue-disabled"));
    click(window, "button-banner-abort");
    settle(window, &f);
    assert_eq!(f.bridge().ops(), [RepoOp::Abort]);
}

// ------------------------------------------------------------------ real repositories

#[gpui::test]
fn the_left_panel_lists_the_repository(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, None);
    assert!(shown(window, "tree-row-b:main"));
    assert!(shown(window, "tree-row-r:origin/main"));
    assert!(shown(window, "tree-row-r:origin/topic"));
    assert!(shown(window, "tree-row-t:v1.0"));
    assert!(shown(window, "tree-row-s0-WIP on main: parked"));
    assert!(shown(window, "status-path:/home/ana/code/shop"));
    // A remote branch: click selects its commit, double-click checks it out.
    click(window, "tree-row-r:origin/topic");
    assert_eq!(f.state().sel, Selection::Commit(oid(3)));
    f.store.checkout_branch("topic", CheckoutPolicy::Refuse);
    settle(window, &f);
    assert!(
        f.bridge()
            .ops()
            .iter()
            .any(|op| matches!(op, RepoOp::Checkout { target, .. } if target == "topic"))
    );
}

#[gpui::test]
fn the_commit_form_hides_the_demo_signing_note(cx: &mut TestAppContext) {
    let (_f, _view, window) = shop(cx, None);
    assert!(shown(window, "working-changes"));
    assert!(shown(window, "commit:Commit 1 file"));
    assert!(!shown(window, "signing"));
}

#[gpui::test]
fn continue_without_conflicts_goes_to_the_core(cx: &mut TestAppContext) {
    let snap = RepoSnapshot {
        conflicted: Vec::new(),
        ..in_merge()
    };
    let (f, _view, window) = shop(cx, Some(snap));
    assert!(shown(
        window,
        "banner-detail:No conflicts left — continue to finish"
    ));
    click(window, "button-banner-continue-enabled");
    settle(window, &f);
    assert_eq!(f.bridge().ops().len(), 1);
    assert!(matches!(f.bridge().ops()[0], RepoOp::Continue));
}

#[gpui::test]
fn continue_with_conflicts_explains_instead(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, Some(in_merge()));
    click(window, "button-banner-continue-disabled");
    settle(window, &f);
    assert_eq!(f.bridge().ops(), []);
    assert!(
        f.toasts()
            .contains(&"Resolve and stage every conflicted file first".to_owned())
    );
}

#[gpui::test]
fn restoring_a_file_is_not_connected_yet(cx: &mut TestAppContext) {
    let (f, _view, window) = shop(cx, None);
    f.store.select(&oid(4));
    settle(window, &f);
    click(window, "icon-button-restore-src/cart.ts");
    assert!(
        f.toasts()
            .contains(&"Restoring a file from a commit isn't connected yet.".to_owned())
    );
}
