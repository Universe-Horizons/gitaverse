//! Compile-time checks standing in for parts of `ports.type.test.ts` (waived as a whole in
//! `PARITY.md`): every port is object-safe, `Send + Sync`, and returns `Send` futures and
//! `'static` streams. These tests pass as soon as they compile.

use std::sync::Arc;

use gitaverse_kernel::{BoxFuture, CallOptions, ResultStream};

use crate::{
    BlobPort, BranchPort, ClockPort, ColumnarBatch, CommitLogPort, CommitPort, ConfigPort,
    DiffPort, DocumentStorePort, EnvPort, FileHistoryPort, FileSystemPort, FileWatcherPort,
    GitEngine, GpgPort, GraphLayoutPort, GraphSourcePort, GraphStoreView, HooksPort,
    HttpClientPort, MaintenancePort, ProcessSpawnerPort, RefUpdatePort, RefsPort,
    RepositoryDiscoveryPort, ResetPort, RevertPort, StashPort, StatusPort, SubmodulePort, TagPort,
    WorkingTreePort, WorktreePort,
};

fn send_sync<T: Send + Sync + ?Sized>() {}
fn send<T: Send>(_: &T) {}

#[test]
fn every_port_is_object_safe_send_and_sync() {
    send_sync::<dyn RepositoryDiscoveryPort>();
    send_sync::<dyn GraphSourcePort>();
    send_sync::<dyn GraphLayoutPort>();
    send_sync::<dyn GraphStoreView>();
    send_sync::<dyn CommitLogPort>();
    send_sync::<dyn RefsPort>();
    send_sync::<dyn StatusPort>();
    send_sync::<dyn DiffPort>();
    send_sync::<dyn BlobPort>();
    send_sync::<dyn FileHistoryPort>();
    send_sync::<dyn ConfigPort>();
    send_sync::<dyn WorkingTreePort>();
    send_sync::<dyn CommitPort>();
    send_sync::<dyn BranchPort>();
    send_sync::<dyn TagPort>();
    send_sync::<dyn StashPort>();
    send_sync::<dyn ResetPort>();
    send_sync::<dyn RevertPort>();
    send_sync::<dyn RefUpdatePort>();
    send_sync::<dyn WorktreePort>();
    send_sync::<dyn SubmodulePort>();
    send_sync::<dyn HooksPort>();
    send_sync::<dyn MaintenancePort>();
    send_sync::<dyn ProcessSpawnerPort>();
    send_sync::<dyn FileSystemPort>();
    send_sync::<dyn FileWatcherPort>();
    send_sync::<dyn ClockPort>();
    send_sync::<dyn EnvPort>();
    send_sync::<dyn DocumentStorePort>();
    send_sync::<dyn HttpClientPort>();
    send_sync::<dyn GpgPort>();
    send_sync::<GitEngine>();
}

#[test]
fn async_methods_return_send_futures_and_streams_are_static() {
    // Never called: only the types are checked.
    fn check(
        layout: &dyn GraphLayoutPort,
        store: &dyn GraphStoreView,
        source: &dyn GraphSourcePort,
        repo: &gitaverse_domain::RepositoryInfo,
        query: &crate::GraphQuery,
        opts: &CallOptions,
    ) {
        let options = crate::LaneLayoutOptions::default();
        let future = layout.extend(store, 0, 1, &options, opts);
        send(&future);
        let _: BoxFuture<'_, _> = future;
        let stream: ResultStream<ColumnarBatch> = source.stream(repo, query, opts);
        let _owned: Box<dyn std::any::Any + Send> = Box::new(stream);
    }
    let _ = check;
    let _: Option<Arc<dyn RefsPort>> = None;
}
