//! Port of `workspaces/index.test.ts` (the module half; the package-barrel half belongs to
//! `gitaverse-application`) and `workspaces/workspaces.type.test.ts` (compile-time checks of the
//! public signatures).

#![allow(
    clippy::unwrap_used,
    dead_code,
    reason = "test code: the type checks are functions that are compiled, not called"
)]

use std::future::Future;
use std::sync::Arc;

use gitaverse_app_workspaces::{
    BulkAction, BulkOptions, BulkResult, LaunchpadFilters, LaunchpadOptions, LaunchpadResult,
    LaunchpadService, ListOptions, WipOptions, WipReport, WipService, Workspace, WorkspaceKind,
    WorkspaceRecord, WorkspaceRepo, WorkspaceService, WorkspaceServices, WorkspaceServicesDeps,
    create_workspace_services,
};
use gitaverse_kernel::{CallOptions, Result};

mod module_barrel {
    use super::*;

    #[test]
    fn exports_the_services_of_the_plan() {
        // The services and the factory are root items (TS: `typeof x === 'function'`).
        let factory: fn(WorkspaceServicesDeps) -> WorkspaceServices = create_workspace_services;
        let _ = factory;
        let names = [
            std::any::type_name::<WorkspaceService>(),
            std::any::type_name::<LaunchpadService>(),
            std::any::type_name::<WipService>(),
        ];
        assert!(
            names
                .iter()
                .all(|n| n.starts_with("gitaverse_app_workspaces::"))
        );
    }
}

/// `T` is the output of `f`'s future.
fn returns<T, F: Future<Output = T>>(_f: &F) {}

mod public_types {
    use super::*;

    /// Service methods return `Result` futures and take `CallOptions` last.
    async fn service_methods_return_result_and_take_call_options_last(
        ws: &WorkspaceService,
        lp: &LaunchpadService,
        wip: &WipService,
        o: &CallOptions,
    ) {
        let (lo, bo, lf, lpo, wo) = (
            ListOptions::default(),
            BulkOptions::default(),
            LaunchpadFilters::default(),
            LaunchpadOptions::default(),
            WipOptions::default(),
        );
        let list = ws.list(&lo, o);
        returns::<Result<Vec<Workspace>>, _>(&list);
        let relocate = ws.relocate("r", "/p", o);
        returns::<Result<WorkspaceRepo>, _>(&relocate);
        let action: BulkAction = BulkAction::Fetch;
        let bulk = ws.bulk(action, "w", &bo, o);
        returns::<Result<BulkResult>, _>(&bulk);
        let items = lp.items("w", &lf, &lpo, o);
        returns::<Result<LaunchpadResult>, _>(&items);
        let repos = wip.repos("w", &wo, o);
        returns::<Result<WipReport>, _>(&repos);
    }

    fn send_sync<T: Send + Sync>() {}

    #[test]
    fn workspace_views_carry_what_the_record_stores() {
        fn kind_of_view(w: &Workspace) -> WorkspaceKind {
            w.kind
        }
        fn kind_of_record(w: &WorkspaceRecord) -> WorkspaceKind {
            w.kind
        }
        fn repos_of(w: &Workspace) -> &Vec<WorkspaceRepo> {
            &w.repos
        }
        let _ = (kind_of_view, kind_of_record, repos_of);
        // Services are shared across threads.
        send_sync::<WorkspaceService>();
        send_sync::<LaunchpadService>();
        send_sync::<WipService>();
        send_sync::<Arc<WorkspaceService>>();
    }

    #[test]
    fn service_futures_are_send() {
        fn send<T: Send>(_: &T) {}
        let check = |ws: &WorkspaceService, o: &CallOptions| {
            send(&ws.bulk(BulkAction::Open, "w", &BulkOptions::default(), o));
            send(&ws.sync_folder("/x", &gitaverse_app_workspaces::ScanOptions::default(), o));
            send(&ws.import_code_workspace("/x", o));
        };
        let _ = check;
        let _ = service_methods_return_result_and_take_call_options_last;
    }
}
