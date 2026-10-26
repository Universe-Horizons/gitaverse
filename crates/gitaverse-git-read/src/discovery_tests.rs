//! Port of `read/discovery.test.ts`.

use std::path::{Path, PathBuf};

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::{CallOptions, CancellationToken, ErrorCode};
use gitaverse_ports::InitOptions;
use serde_json::json;

use crate::test_support::{FakeRepoOptions, err_code, fake_repo, repo, unwrap};
use crate::test_util::{UnitOpts, unit, unit_engine};

const A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[derive(Default)]
struct Facts<'a> {
    git_dir: Option<&'a str>,
    common: Option<&'a str>,
    bare: bool,
    format: Option<&'a str>,
    inside: Option<bool>,
    prefix: Option<&'a str>,
    head: Option<String>,
}

fn facts(o: Facts<'_>) -> String {
    let mut l: Vec<String> = vec![
        o.git_dir.unwrap_or("/repo/.git").to_owned(),
        o.common.unwrap_or("/repo/.git").to_owned(),
        o.bare.to_string(),
        "false".to_owned(),
        o.format.unwrap_or("sha1").to_owned(),
        o.inside.unwrap_or(true).to_string(),
        o.prefix.unwrap_or("").to_owned(),
    ];
    if let Some(h) = o.head {
        l.push(h);
    }
    l.push(String::new());
    l.join("\n")
}

fn head_a() -> String {
    A.to_owned()
}

const REV_PARSE_ARGS: [&str; 13] = [
    "rev-parse",
    "--path-format=absolute",
    "--absolute-git-dir",
    "--git-common-dir",
    "--is-bare-repository",
    "--is-shallow-repository",
    "--show-object-format",
    "--is-inside-work-tree",
    "--show-prefix",
    "--verify",
    "-q",
    "--end-of-options",
    "HEAD",
];

fn o() -> CallOptions {
    CallOptions::default()
}

fn json<T: serde::Serialize>(x: &T) -> serde_json::Value {
    serde_json::to_value(x).unwrap()
}

fn cwds(u: &crate::test_util::UnitEngine) -> Vec<Option<PathBuf>> {
    u.calls().iter().map(|c| c.spec.cwd.clone()).collect()
}

#[test]
fn discovers_from_a_subdirectory_rev_parse_and_symbolic_ref_in_that_directory() {
    let u = unit_engine(UnitOpts {
        dirs: vec!["/repo/src/deep"],
        ..UnitOpts::default()
    });
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        prefix: Some("src/deep/"),
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    let info = unwrap(smol::block_on(
        u.engine
            .discovery
            .discover(Path::new("/repo/src/deep"), &o()),
    ));
    assert_eq!(
        json(&info),
        json!({
            "id": "%2Frepo%2F.git",
            "worktree": "/repo",
            "gitDir": "/repo/.git",
            "commonDir": "/repo/.git",
            "isBare": false,
            "isShallow": false,
            "objectFormat": "sha1",
        })
    );
    assert_eq!(u.args(0), REV_PARSE_ARGS);
    assert_eq!(
        u.args(1),
        ["symbolic-ref", "-q", "--end-of-options", "HEAD"]
    );
    let deep = Some(PathBuf::from("/repo/src/deep"));
    assert_eq!(cwds(&u), [deep.clone(), deep]);
}

#[test]
fn a_file_is_discovered_through_its_directory_windows_paths_use_windows_rules() {
    let u = unit_engine(UnitOpts {
        files: vec![("/repo/README.md", "x".to_owned())],
        ..UnitOpts::default()
    });
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    unwrap(smol::block_on(
        u.engine
            .discovery
            .discover(Path::new("/repo/README.md"), &o()),
    ));
    assert_eq!(u.calls()[0].spec.cwd, Some(PathBuf::from("/repo")));
    smol::block_on(u.engine.dispose());

    let u = unit_engine(UnitOpts {
        windows_fs: true,
        files: vec![("C:\\work\\repo\\file.txt", "x".to_owned())],
        ..UnitOpts::default()
    });
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        git_dir: Some("C:/work/repo/.git"),
        common: Some("C:/work/repo/.git"),
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    let info = unwrap(smol::block_on(
        u.engine
            .discovery
            .discover(Path::new("C:\\work\\repo\\file.txt"), &o()),
    ));
    assert_eq!(u.calls()[0].spec.cwd, Some(PathBuf::from("C:\\work\\repo")));
    assert_eq!(info.worktree.unwrap().as_str(), "C:\\work\\repo");
    assert_eq!(
        err_code(smol::block_on(
            u.engine
                .discovery
                .discover(Path::new("C:\\work\\missing"), &o())
        )),
        ErrorCode::NotFound
    );
}

#[test]
fn missing_relative_and_empty_paths() {
    let u = unit();
    let discover = |p: &str| smol::block_on(u.engine.discovery.discover(Path::new(p), &o()));
    assert_eq!(err_code(discover("/nope")), ErrorCode::NotFound);
    assert_eq!(err_code(discover("relative")), ErrorCode::InvalidArgument);
    assert_eq!(err_code(discover("")), ErrorCode::InvalidArgument);
    assert_eq!(err_code(discover("/a\0b")), ErrorCode::InvalidArgument);
    assert!(u.calls().is_empty());
}

#[test]
fn outside_a_repository_is_not_a_repository_classified_from_stderr() {
    let u = unit_engine(UnitOpts {
        dirs: vec!["/tmp"],
        ..UnitOpts::default()
    });
    let stderr = "fatal: not a git repository (or any of the parent directories): .git\n";
    u.spawner.on(["rev-parse"]).stderr(stderr).exit(128);
    u.spawner.on(["symbolic-ref"]).stderr(stderr).exit(128);
    assert_eq!(
        err_code(smol::block_on(
            u.engine.discovery.discover(Path::new("/tmp"), &o())
        )),
        ErrorCode::NotARepository
    );
}

#[test]
fn head_branch_detached_unborn_bare_repositories_probe_their_git_dir() {
    let u = unit();
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).exit(1);
    u.spawner
        .on(["rev-parse"])
        .stdout(facts(Facts::default()))
        .exit(1);
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/trunk\n");
    let head = |r: &gitaverse_domain::RepositoryInfo| {
        unwrap(smol::block_on(u.engine.discovery.head(r, &o())))
    };
    assert_eq!(
        json(&head(&repo())),
        json!({ "kind": "branch", "ref": "refs/heads/main", "oid": A })
    );
    assert_eq!(
        json(&head(&repo())),
        json!({ "kind": "detached", "oid": A })
    );
    assert_eq!(
        json(&head(&repo())),
        json!({ "kind": "unborn", "ref": "refs/heads/trunk" })
    );
    let s = "5".repeat(64);
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        git_dir: Some("/repo.git"),
        common: Some("/repo.git"),
        bare: true,
        inside: Some(false),
        format: Some("sha256"),
        head: Some(s.clone()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    let bare = fake_repo(FakeRepoOptions {
        bare: true,
        ..FakeRepoOptions::default()
    });
    assert_eq!(
        json(&head(&bare)),
        json!({ "kind": "branch", "ref": "refs/heads/main", "oid": s })
    );
    assert_eq!(
        u.calls().last().unwrap().spec.cwd,
        Some(PathBuf::from("/repo.git"))
    );
}

#[test]
fn inside_the_git_directory_of_a_non_bare_repository_redone_from_its_worktree() {
    let u = unit_engine(UnitOpts {
        dirs: vec!["/repo/.git/refs"],
        ..UnitOpts::default()
    });
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        inside: Some(false),
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        head: Some(head_a()),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    let info = unwrap(smol::block_on(
        u.engine
            .discovery
            .discover(Path::new("/repo/.git/refs"), &o()),
    ));
    assert_eq!(info.worktree.unwrap().as_str(), "/repo");
    let refs = Some(PathBuf::from("/repo/.git/refs"));
    let root = Some(PathBuf::from("/repo"));
    assert_eq!(cwds(&u), [refs.clone(), refs, root.clone(), root]);
}

#[test]
fn malformed_rev_parse_output_is_parse_error() {
    let u = unit();
    u.spawner.on(["rev-parse"]).stdout("only\ntwo\n");
    u.spawner.on(["symbolic-ref"]).stdout("");
    assert_eq!(
        err_code(smol::block_on(u.engine.discovery.head(&repo(), &o()))),
        ErrorCode::ParseError
    );
}

#[test]
fn operation_state_reads_the_state_files_no_process() {
    let u = unit_engine(UnitOpts {
        files: vec![("/repo/.git/CHERRY_PICK_HEAD", format!("{A}\n"))],
        ..UnitOpts::default()
    });
    assert_eq!(
        json(&unwrap(smol::block_on(
            u.engine.discovery.operation_state(&repo(), &o())
        ))),
        json!({ "kind": "cherryPick", "head": A })
    );
    assert!(u.calls().is_empty());
}

#[test]
fn init_options_to_flags_then_discovery_of_the_new_repository() {
    let u = unit_engine(UnitOpts {
        dirs: vec!["/new"],
        ..UnitOpts::default()
    });
    u.spawner.on(["init"]).exit(0);
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        git_dir: Some("/new/.git"),
        common: Some("/new/.git"),
        format: Some("sha256"),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/trunk\n");
    let info = unwrap(smol::block_on(u.engine.discovery.init(
        Path::new("/new"),
        &InitOptions {
            bare: false,
            initial_branch: Some("trunk".to_owned()),
            object_format: Some(ObjectFormat::Sha256),
        },
        &o(),
    )));
    assert_eq!(info.object_format, ObjectFormat::Sha256);
    assert_eq!(
        u.args(0),
        [
            "init",
            "--quiet",
            "--initial-branch=trunk",
            "--object-format=sha256",
            "--end-of-options",
            "/new",
        ]
    );
    assert!(!u.calls()[0].spec.env.contains_key("GIT_OPTIONAL_LOCKS"));
    u.spawner.on(["init"]).exit(0);
    u.spawner.on(["rev-parse"]).stdout(facts(Facts {
        git_dir: Some("/new.git"),
        common: Some("/new.git"),
        bare: true,
        inside: Some(false),
        ..Facts::default()
    }));
    u.spawner.on(["symbolic-ref"]).stdout("refs/heads/main\n");
    u.fs.seed_dir("/new.git");
    unwrap(smol::block_on(u.engine.discovery.init(
        Path::new("/new.git"),
        &InitOptions {
            bare: true,
            ..InitOptions::default()
        },
        &o(),
    )));
    assert_eq!(
        u.args(3),
        ["init", "--quiet", "--bare", "--end-of-options", "/new.git"]
    );
}

#[test]
fn init_refusals_and_failures() {
    let u = unit();
    for branch in ["a..b", "-x", "a b", "x.lock", ""] {
        let init = InitOptions {
            initial_branch: Some(branch.to_owned()),
            ..InitOptions::default()
        };
        assert_eq!(
            err_code(smol::block_on(u.engine.discovery.init(
                Path::new("/x"),
                &init,
                &o()
            ))),
            ErrorCode::InvalidArgument,
            "{branch}"
        );
    }
    assert_eq!(
        err_code(smol::block_on(u.engine.discovery.init(
            Path::new("x"),
            &InitOptions::default(),
            &o()
        ))),
        ErrorCode::InvalidArgument
    );
    assert!(u.calls().is_empty());
    u.spawner
        .on(["init"])
        .stderr("fatal: cannot mkdir /root/x: Permission denied\n")
        .exit(128);
    assert_eq!(
        err_code(smol::block_on(u.engine.discovery.init(
            Path::new("/root/x"),
            &InitOptions::default(),
            &o()
        ))),
        ErrorCode::Io
    );
}

#[test]
fn aborted_signals_are_cancelled_before_any_work() {
    let u = unit_engine(UnitOpts {
        dirs: vec!["/repo"],
        ..UnitOpts::default()
    });
    let token = CancellationToken::new();
    token.cancel();
    let c = CallOptions::with_cancel(token);
    let d = &u.engine.discovery;
    assert_eq!(
        err_code(smol::block_on(d.discover(Path::new("/repo"), &c))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(d.head(&repo(), &c))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(d.operation_state(&repo(), &c))),
        ErrorCode::Cancelled
    );
    assert_eq!(
        err_code(smol::block_on(d.init(
            Path::new("/x"),
            &InitOptions::default(),
            &c
        ))),
        ErrorCode::Cancelled
    );
    assert!(u.calls().is_empty());
}
