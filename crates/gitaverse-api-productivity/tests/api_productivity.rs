//! The run-time half of `api-productivity.type.test.ts`: the group registers exactly the
//! declared methods and events, in feature namespaces, and composes with the read group. The
//! compile-time cases (`expectTypeOf`) are checked by the compiler: the marker types carry the
//! parameter and result types, and the services implement the group's traits.

#![allow(
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions"
)]

mod support;

use std::collections::BTreeSet;
use std::sync::Arc;

use gitaverse_api::{
    ApiLimits, ApiServer, ApiServerDeps, Event, Method, READ_EVENT_NAMES, READ_METHOD_NAMES,
    ReadDeps, ReadRegistry,
};
use gitaverse_api_productivity::{
    PRODUCTIVITY_EVENT_NAMES, PRODUCTIVITY_METHOD_NAMES, ProductivityDeps, ProductivityServices,
    ProductivitySessions, events, methods, productivity_methods,
};
use gitaverse_application_testing::{TestSessionOptions, create_test_session};
use support::run;

/// Every method marker's name, in declaration order.
fn marker_method_names() -> Vec<&'static str> {
    use methods::*;
    vec![
        BlameFile::NAME,
        SearchQuery::NAME,
        SearchRebuild::NAME,
        AuthorsList::NAME,
        SettingsGet::NAME,
        SettingsGetAll::NAME,
        SettingsSet::NAME,
        SettingsReset::NAME,
        SettingsDefinitions::NAME,
        KeybindingsResolve::NAME,
        KeybindingsSetUser::NAME,
        KeybindingsImport::NAME,
        KeybindingsExport::NAME,
        ThemesList::NAME,
        ThemesGet::NAME,
        ThemesActive::NAME,
        ProfilesList::NAME,
        ProfilesGet::NAME,
        ProfilesCreate::NAME,
        ProfilesUpdate::NAME,
        ProfilesSwitch::NAME,
        ProfilesRemove::NAME,
        WorkspacesList::NAME,
        WorkspacesGet::NAME,
        WorkspacesCreate::NAME,
        WorkspacesUpdate::NAME,
        WorkspacesRemove::NAME,
        WorkspacesReorder::NAME,
        WorkspacesAddRepo::NAME,
        WorkspacesRemoveRepo::NAME,
        WorkspacesInclude::NAME,
        WorkspacesSetFavourite::NAME,
        WorkspacesSetAlias::NAME,
        WorkspacesImportCodeWorkspace::NAME,
        WorkspacesSyncFolder::NAME,
        WorkspacesRefresh::NAME,
        WorkspacesRelocate::NAME,
        WorkspacesMissing::NAME,
        WorkspacesBulk::NAME,
        InboxItems::NAME,
        WipRepos::NAME,
        FilesRead::NAME,
        FilesWrite::NAME,
        FilesVersion::NAME,
        FilesChangedSince::NAME,
        TerminalOpen::NAME,
        TerminalWrite::NAME,
        TerminalResize::NAME,
        TerminalClose::NAME,
        TerminalList::NAME,
        TerminalReplay::NAME,
        NotificationsNotify::NAME,
        NotificationsReset::NAME,
        FoldersScan::NAME,
        FoldersRepos::NAME,
    ]
}

fn marker_event_names() -> Vec<&'static str> {
    use events::*;
    vec![
        SettingsChanged::NAME,
        ProfileChanged::NAME,
        WorkspacesChanged::NAME,
        WorkspacesBulkProgress::NAME,
        NotificationDelivered::NAME,
        TerminalOpened::NAME,
        TerminalData::NAME,
        TerminalCwd::NAME,
        TerminalResized::NAME,
        TerminalExited::NAME,
        TerminalClosed::NAME,
        FoldersScanProgress::NAME,
    ]
}

#[test]
fn the_group_registers_a_handler_for_every_schema_and_an_event_schema_for_every_event() {
    run(|spawn| async move {
        let _ = spawn;
        let s = create_test_session(TestSessionOptions::default())
            .await
            .expect("session");
        let group = productivity_methods(ProductivityDeps {
            services: ProductivityServices::default(),
            sessions: Arc::clone(&s.registry) as Arc<dyn ProductivitySessions>,
        });
        assert_eq!(group.name(), "productivity");
        assert_eq!(group.method_names(), PRODUCTIVITY_METHOD_NAMES);
        assert_eq!(group.event_names(), PRODUCTIVITY_EVENT_NAMES);
        assert_eq!(marker_method_names(), PRODUCTIVITY_METHOD_NAMES);
        s.dispose().await;
    });
}

#[test]
fn the_client_helper_subscribes_to_every_event_of_the_group() {
    // The rigs subscribe to `PRODUCTIVITY_EVENT_NAMES`; every event marker is among them.
    assert_eq!(marker_event_names(), PRODUCTIVITY_EVENT_NAMES);
}

#[test]
fn no_method_or_event_name_collides_with_the_read_group() {
    run(|spawn| async move {
        let s = create_test_session(TestSessionOptions::default())
            .await
            .expect("session");
        let read: BTreeSet<&str> = READ_METHOD_NAMES.iter().copied().collect();
        assert!(PRODUCTIVITY_METHOD_NAMES.iter().all(|n| !read.contains(n)));
        let read_events: BTreeSet<&str> = READ_EVENT_NAMES.iter().copied().collect();
        assert!(
            PRODUCTIVITY_EVENT_NAMES
                .iter()
                .all(|n| !read_events.contains(n))
        );
        // The server refuses a name registered twice, so composing both groups proves it too.
        let server = ApiServer::new(ApiServerDeps {
            groups: vec![
                read_methods_of(&s),
                productivity_methods(ProductivityDeps {
                    services: ProductivityServices::default(),
                    sessions: Arc::clone(&s.registry) as Arc<dyn ProductivitySessions>,
                }),
            ],
            clock: Arc::new(s.clock.clone()),
            limits: ApiLimits::default(),
            spawn,
        })
        .expect("server");
        assert_eq!(
            server.method_names().len(),
            READ_METHOD_NAMES.len() + PRODUCTIVITY_METHOD_NAMES.len()
        );
        server.dispose().await;
        s.dispose().await;
    });
}

fn read_methods_of(s: &gitaverse_application_testing::TestSession) -> gitaverse_api::MethodGroup {
    gitaverse_api::read_methods(ReadDeps::new(
        Arc::clone(&s.registry) as Arc<dyn ReadRegistry>,
        Arc::new(s.clock.clone()),
        "0.6.0-test",
    ))
}

#[test]
fn every_method_name_is_a_distinct_dotted_name_in_a_feature_namespace() {
    let prefixes: BTreeSet<&str> = PRODUCTIVITY_METHOD_NAMES
        .iter()
        .map(|n| n.split('.').next().unwrap())
        .collect();
    assert_eq!(
        prefixes.into_iter().collect::<Vec<_>>(),
        [
            "authors",
            "blame",
            "files",
            "folders",
            "inbox",
            "keybindings",
            "notifications",
            "profiles",
            "search",
            "settings",
            "terminal",
            "themes",
            "wip",
            "workspaces",
        ]
    );
    let distinct: BTreeSet<&str> = PRODUCTIVITY_METHOD_NAMES.iter().copied().collect();
    assert_eq!(distinct.len(), PRODUCTIVITY_METHOD_NAMES.len());
}
