//! Ports of the service halves of `remote/proxy-service.test.ts` ("`ProxyService`": git
//! configuration reads and writes) and `remote/lfs-service.test.ts` ("`LfsService`"); the pure
//! halves are unit tests in `src/`.

#![allow(
    clippy::needless_pass_by_value,
    clippy::assert_is_empty,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test code: failures are assertions"
)]

mod support;

use std::path::Path;
use std::sync::{Arc, Mutex};

use gitaverse_app_remote::{
    ConfigChange, GitProxyChange, GitProxyConfig, LFS_ATTRIBUTES, LfsService, LfsServiceDeps,
    ProxyService,
};
use gitaverse_app_session::RepoLockEvent;
use gitaverse_domain::ChangeArea;
use gitaverse_kernel::{CallOptions, ErrorCode};
use gitaverse_ports::{ConfigScope, LfsStatus};
use gitaverse_testing::FileSystemOp;
use support::world::{RemoteWorld, RemoteWorldOptions, WorldHarness, world_harness};
use support::{block, code_of, value};

fn harness() -> WorldHarness {
    block(world_harness(RemoteWorld::new()))
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn write_starts(h: &WorldHarness) -> (Arc<Mutex<Vec<Vec<ChangeArea>>>>, gitaverse_kernel::Release) {
    let writes: Arc<Mutex<Vec<Vec<ChangeArea>>>> = Arc::default();
    let record = Arc::clone(&writes);
    let sub = h.session.lock.events.on(move |e| {
        if let RepoLockEvent::WriteStart { touches } = e {
            record.lock().unwrap().push(touches.clone());
        }
    });
    (writes, sub)
}

// --- ProxyService ------------------------------------------------------------------------------------

#[test]
fn reads_and_writes_http_proxy_and_http_ssl_ca_info_under_the_write_lock() {
    let h = harness();
    let p = ProxyService::new();
    assert_eq!(
        value(block(p.read(&h.session, &o()))),
        GitProxyConfig {
            proxy: None,
            ca_info: None,
        }
    );
    let (writes, _sub) = write_starts(&h);
    value(block(p.write(
        &h.session,
        &GitProxyChange {
            proxy: ConfigChange::Set("http://proxy.test:3128".to_owned()),
            ca_info: ConfigChange::Set("/etc/ssl/corp.pem".to_owned()),
        },
        ConfigScope::Global,
        &o(),
    )));
    assert_eq!(*writes.lock().unwrap(), [vec![ChangeArea::Config]]);
    assert_eq!(
        value(block(p.read(&h.session, &o()))),
        GitProxyConfig {
            proxy: Some("http://proxy.test:3128".to_owned()),
            ca_info: Some("/etc/ssl/corp.pem".to_owned()),
        }
    );
    value(block(p.write(
        &h.session,
        &GitProxyChange {
            proxy: ConfigChange::Unset,
            ca_info: ConfigChange::Keep,
        },
        ConfigScope::Local,
        &o(),
    )));
    assert_eq!(h.world.get_config("http.proxy"), None);
    assert_eq!(
        h.world.get_config("http.sslCAInfo").as_deref(),
        Some("/etc/ssl/corp.pem")
    );
    block(h.dispose());
}

#[test]
fn refuses_invalid_values_without_writing_anything() {
    let h = harness();
    let p = ProxyService::new();
    for change in [
        GitProxyChange {
            proxy: ConfigChange::Set("http://u:fake@p.test".to_owned()),
            ..GitProxyChange::default()
        },
        GitProxyChange {
            ca_info: ConfigChange::Set("rel.pem".to_owned()),
            ..GitProxyChange::default()
        },
    ] {
        assert!(block(p.write(&h.session, &change, ConfigScope::Local, &o())).is_err());
    }
    assert!(!h.world.config().iter().any(|e| e.key.starts_with("http.")));
    block(h.dispose());
}

#[test]
fn reports_config_failures() {
    let h = harness();
    let p = ProxyService::new();
    h.world.fail_next("config.get", ErrorCode::Io);
    assert!(block(p.read(&h.session, &o())).is_err());
    h.world.fail_next("config.get", ErrorCode::Io);
    h.world.fail_next("config.get", ErrorCode::Io);
    assert!(block(p.read(&h.session, &o())).is_err());
    h.world.fail_next("config.set", ErrorCode::Io);
    assert!(
        block(p.write(
            &h.session,
            &GitProxyChange {
                proxy: ConfigChange::Set("http://p.test".to_owned()),
                ..GitProxyChange::default()
            },
            ConfigScope::Local,
            &o(),
        ))
        .is_err()
    );
    block(h.dispose());
}

#[test]
fn second_read_failure_is_reported_too() {
    let h = harness();
    let p = ProxyService::new();
    // First get succeeds, second fails.
    h.world.fail_nth("config.get", 2, ErrorCode::Io);
    assert!(block(p.read(&h.session, &o())).is_err());
    block(h.dispose());
}

// --- LfsService ----------------------------------------------------------------------------------------

fn lfs_of(h: &WorldHarness) -> LfsService {
    LfsService::new(LfsServiceDeps {
        remote: h.world.port(),
        fs: Arc::clone(&h.fs),
    })
}

fn patterns(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn reports_the_engine_status() {
    let h = harness();
    assert_eq!(
        value(block(lfs_of(&h).status(&h.session, &o()))),
        LfsStatus {
            installed: true,
            tracked: false,
            patterns: Vec::new(),
        }
    );
    block(h.dispose());
}

#[test]
fn tracks_and_untracks_patterns_in_the_root_gitattributes_under_the_write_lock() {
    let h = harness();
    let lfs = lfs_of(&h);
    let (writes, _sub) = write_starts(&h);
    assert_eq!(
        value(block(lfs.track(
            &h.session,
            &patterns(&["*.psd", "*.mp4"]),
            &o()
        ))),
        patterns(&["*.psd", "*.mp4"])
    );
    assert_eq!(*writes.lock().unwrap(), [vec![ChangeArea::Worktree]]);
    let path = Path::new("/repo/.gitattributes");
    assert_eq!(
        value(block(h.fs.read_text(path, &o()))),
        format!("*.psd {LFS_ATTRIBUTES}\n*.mp4 {LFS_ATTRIBUTES}\n")
    );
    assert!(value(block(lfs.track(&h.session, &patterns(&["*.psd"]), &o()))).is_empty());
    assert_eq!(
        value(block(lfs.untrack(&h.session, &patterns(&["*.psd"]), &o()))),
        patterns(&["*.psd"])
    );
    assert_eq!(
        value(block(h.fs.read_text(path, &o()))),
        format!("*.mp4 {LFS_ATTRIBUTES}\n")
    );
    assert!(value(block(lfs.untrack(&h.session, &patterns(&["*.none"]), &o()))).is_empty());
    block(h.dispose());
}

#[test]
fn refuses_empty_and_invalid_patterns() {
    let h = harness();
    let lfs = lfs_of(&h);
    for p in [patterns(&[]), patterns(&["a b"]), patterns(&["ok", "#bad"])] {
        assert_eq!(
            code_of(block(lfs.track(&h.session, &p, &o()))),
            ErrorCode::InvalidArgument
        );
    }
    block(h.dispose());
}

#[test]
fn refuses_a_bare_repository() {
    let h = block(world_harness(RemoteWorld::with_options(
        &RemoteWorldOptions {
            bare: true,
            ..RemoteWorldOptions::default()
        },
    )));
    let lfs = lfs_of(&h);
    assert_eq!(
        code_of(block(lfs.track(&h.session, &patterns(&["*.psd"]), &o()))),
        ErrorCode::Unsupported
    );
    block(h.dispose());
}

#[test]
fn reports_read_and_write_failures_other_than_a_missing_file() {
    let h = harness();
    let fs = Arc::clone(h.world.local().fs());
    let lfs = lfs_of(&h);
    fs.fail_next(FileSystemOp::ReadText, ErrorCode::Io);
    assert!(block(lfs.track(&h.session, &patterns(&["*.psd"]), &o())).is_err());
    // Nothing to remove: nothing is written, so a failing write does not matter.
    fs.fail_next(FileSystemOp::WriteFileAtomic, ErrorCode::Io);
    assert!(block(lfs.untrack(&h.session, &patterns(&["*.psd"]), &o())).is_ok());
    assert!(block(lfs.track(&h.session, &patterns(&["*.psd"]), &o())).is_err());
    block(h.dispose());
}
