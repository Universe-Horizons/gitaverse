//! Rust-only checks of the defaults and `Debug` forms of the ports moved here in the wave 2
//! consolidation (their TypeScript counterparts are optional members and plain objects).

use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_domain::{ObjectFormat, RepoId, RepoPath, RepositoryInfo};
use gitaverse_kernel::{CallOptions, ResultStream, StreamSummary};

use crate::{
    HostingProviderPort, LaunchedTool, MaintenanceExtrasPort, NetworkOperation, ProcessExit,
    ProviderContext, ProviderFactory, PtySpawnOptions, RemotePathInput, RemotePathMatch,
    RemoteScheme,
};

fn repo() -> RepositoryInfo {
    RepositoryInfo {
        id: RepoId::parse("r").unwrap(),
        worktree: Some(RepoPath::parse("/w").unwrap()),
        git_dir: RepoPath::parse("/w/.git").unwrap(),
        common_dir: RepoPath::parse("/w/.git").unwrap(),
        is_bare: false,
        is_shallow: false,
        object_format: ObjectFormat::Sha1,
    }
}

struct NoExtras;

impl MaintenanceExtrasPort for NoExtras {}

#[test]
fn maintenance_extras_are_not_provided_by_default() {
    let (r, o) = (repo(), CallOptions::default());
    assert!(NoExtras.run_maintenance(&r, &o).is_none());
    assert!(NoExtras.lfs_prune(&r, &o).is_none());
}

struct Minimal;

impl ProviderFactory for Minimal {
    fn id(&self) -> &'static str {
        "minimal"
    }

    fn display_name(&self) -> &'static str {
        "Minimal"
    }

    fn default_hosts(&self) -> &[String] {
        &[]
    }

    fn matches(&self, host: &str) -> bool {
        host == "minimal.example"
    }

    fn create(&self, _ctx: ProviderContext) -> Arc<dyn HostingProviderPort> {
        panic!("not used by these checks")
    }
}

#[test]
fn a_provider_factory_defaults_to_the_generic_split_and_no_oauth() {
    let f = Minimal;
    let input = RemotePathInput {
        host: "minimal.example".to_owned(),
        path: "acme/app".to_owned(),
        scheme: RemoteScheme::Https,
    };
    assert_eq!(f.parse_remote_path(&input), RemotePathMatch::Generic);
    assert_eq!(f.oauth("minimal.example", None), None);
    assert!(f.matches("minimal.example"));
    assert_eq!((f.id(), f.display_name()), ("minimal", "Minimal"));
    assert_eq!(f.default_hosts().len(), 0);
}

#[test]
fn debug_forms_show_no_futures_or_streams() {
    let op = NetworkOperation::<()> {
        progress: ResultStream::new(|_push, _cancel| async {
            Ok(StreamSummary {
                count: 0,
                partial: false,
            })
        }),
        result: Box::pin(std::future::ready(Ok(()))),
    };
    assert!(format!("{op:?}").starts_with("NetworkOperation { progress: "));
    let tool = LaunchedTool {
        pid: Some(7),
        exit: Box::pin(std::future::ready(ProcessExit::default())),
    };
    assert_eq!(format!("{tool:?}"), "LaunchedTool { pid: Some(7), .. }");
}

#[test]
fn a_pty_spawn_defaults_to_80_by_24_without_extra_variables() {
    let o = PtySpawnOptions::new("/work");
    assert_eq!(o.cwd, PathBuf::from("/work"));
    assert_eq!(o.env.len(), 0);
    assert_eq!((o.cols, o.rows), (80, 24));
}
