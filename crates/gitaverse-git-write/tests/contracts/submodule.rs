//! Contract of `SubmodulePort` (ADR-0003 layer C; port of `submodule.contract.ts`).

use gitaverse_domain::SubmoduleState;
use gitaverse_git_fixtures::{CommitOptions as FixtureCommit, Repo, RepoFixture};
use gitaverse_kernel::ErrorCode;
use gitaverse_ports::{
    SubmoduleAddOptions, SubmoduleDeinitOptions, SubmodulePort, SubmoduleUpdateOptions,
};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{WriteSubject, expect_err, git, git_maybe, o, read_worktree, rel, unwrap};

/// The subject of every case.
pub type Subject = WriteSubject<dyn SubmodulePort>;
type Make = ContractMake<Subject>;

/// The local config entries about submodules (empty when none).
fn submodule_config(repo: &Repo) -> String {
    let r = git_maybe(
        repo,
        &["config", "--local", "--get-regexp", "^submodule\\."],
    );
    String::from_utf8_lossy(&r.stdout).trim().to_owned()
}

const FORCE: SubmoduleDeinitOptions = SubmoduleDeinitOptions { force: true };

pub async fn lists_submodules_with_name_path_url_and_state(make: &Make) {
    let s = make.make(S::Submodules).await;
    let list = unwrap(s.port.list(&s.info, &o()).await);
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].name, "lib");
    assert_eq!(list[0].path, rel("vendor/lib"));
    assert_eq!(list[0].state, SubmoduleState::Initialized);
    assert_eq!(
        list[0].head.as_ref().map(ToString::to_string),
        Some(git(&s.repo.repo, &["rev-parse", "HEAD:vendor/lib"]))
    );
    let basic = make.make(S::Basic).await;
    assert_eq!(unwrap(s.port.list(&basic.info, &o()).await), vec![]);
}

pub async fn adds_a_submodule_from_a_local_repository(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let source = RepoFixture::in_env(&s.repo.env)
        .commit("s", FixtureCommit::with_files([("s.txt", "s\n")]))
        .build()
        .expect("the source repository");
    let added = unwrap(
        s.port
            .add(
                &s.info,
                &SubmoduleAddOptions {
                    url: source.path().to_string_lossy().into_owned(),
                    path: rel("deps/with space"),
                    name: Some("dep".to_owned()),
                    branch: None,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(added.name, "dep");
    assert_eq!(added.path, rel("deps/with space"));
    assert_eq!(added.state, SubmoduleState::Initialized);
    assert_eq!(
        added.head.as_ref().map(gitaverse_domain::Oid::as_str),
        Some(source.oid("s"))
    );
    assert_eq!(
        read_worktree(repo, "deps/with space/s.txt").as_deref(),
        Some("s\n")
    );
    assert_eq!(
        git(
            repo,
            &["config", "--file", ".gitmodules", "submodule.dep.path"]
        ),
        "deps/with space"
    );
}

pub async fn refuses_urls_starting_with_dash_and_paths_that_exist(make: &Make) {
    let s = make.make(S::Submodules).await;
    let add = |url: &str, path: &str| SubmoduleAddOptions {
        url: url.to_owned(),
        path: rel(path),
        name: None,
        branch: None,
    };
    expect_err(
        s.port
            .add(&s.info, &add("--upload-pack=evil", "x"), &o())
            .await,
        ErrorCode::InvalidArgument,
    );
    expect_err(
        s.port
            .add(
                &s.info,
                &add("https://example.invalid/x.git", "vendor/lib"),
                &o(),
            )
            .await,
        ErrorCode::PreconditionFailed,
    );
}

pub async fn deinitialises_re_initialises_and_updates(make: &Make) {
    let s = make.make(S::Submodules).await;
    let repo = &s.repo.repo;
    let lib = rel("vendor/lib");
    unwrap(s.port.deinit(&s.info, &lib, &FORCE, &o()).await);
    assert_eq!(
        unwrap(s.port.list(&s.info, &o()).await)[0].state,
        SubmoduleState::Uninitialized
    );
    assert_eq!(read_worktree(repo, "vendor/lib/lib.txt"), None);
    unwrap(
        s.port
            .init(&s.info, Some(std::slice::from_ref(&lib)), &o())
            .await,
    );
    assert!(submodule_config(repo).contains("submodule.lib.url"));
    unwrap(
        s.port
            .update(
                &s.info,
                &SubmoduleUpdateOptions {
                    paths: vec![lib.clone()],
                    ..SubmoduleUpdateOptions::default()
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        unwrap(s.port.list(&s.info, &o()).await)[0].state,
        SubmoduleState::Initialized
    );
    assert_eq!(
        read_worktree(repo, "vendor/lib/lib.txt").as_deref(),
        Some("library\n")
    );
    unwrap(
        s.port
            .deinit(
                &s.info,
                &lib,
                &SubmoduleDeinitOptions { force: false },
                &o(),
            )
            .await,
    );
    unwrap(
        s.port
            .update(
                &s.info,
                &SubmoduleUpdateOptions {
                    paths: vec![],
                    init: true,
                    recursive: true,
                },
                &o(),
            )
            .await,
    );
    assert_eq!(
        unwrap(s.port.list(&s.info, &o()).await)[0].state,
        SubmoduleState::Initialized
    );
    unwrap(s.port.init(&s.info, None, &o()).await);
}

pub async fn removes_a_submodule_leaving_no_residue(make: &Make) {
    let s = make.make(S::Submodules).await;
    let repo = &s.repo.repo;
    let lib = rel("vendor/lib");
    unwrap(s.port.remove(&s.info, &lib, &o()).await);
    assert_eq!(unwrap(s.port.list(&s.info, &o()).await), vec![]);
    assert_eq!(submodule_config(repo), "");
    assert!(!repo.common_dir().join("modules").join("lib").exists());
    assert!(!repo.path().join("vendor").join("lib").exists());
    assert!(!git(repo, &["ls-files", "--stage"]).contains("160000"));
    assert!(
        !read_worktree(repo, ".gitmodules")
            .unwrap_or_default()
            .contains("lib")
    );
    expect_err(
        s.port.remove(&s.info, &lib, &o()).await,
        ErrorCode::NotFound,
    );
}

pub async fn removes_an_uninitialised_submodule_too(make: &Make) {
    let s = make.make(S::Submodules).await;
    let repo = &s.repo.repo;
    let lib = rel("vendor/lib");
    unwrap(s.port.deinit(&s.info, &lib, &FORCE, &o()).await);
    unwrap(s.port.remove(&s.info, &lib, &o()).await);
    assert_eq!(submodule_config(repo), "");
    assert!(!git(repo, &["ls-files", "--stage"]).contains("160000"));
}

/// Binds the suite: one `#[test]` per case.
macro_rules! submodule_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::submodule, $make;
            lists_submodules_with_name_path_url_and_state,
            adds_a_submodule_from_a_local_repository,
            refuses_urls_starting_with_dash_and_paths_that_exist,
            deinitialises_re_initialises_and_updates,
            removes_a_submodule_leaving_no_residue,
            removes_an_uninitialised_submodule_too,
        );
    };
}
