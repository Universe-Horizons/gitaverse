//! Port of `settings/settings.int.test.ts`: integration tests on the real machine. The global git
//! config sync runs through real git in a temporary `HOME` (`IsolatedGitEnv`), external tools
//! are launched through the real process spawner (`gitaverse-adapter-os`) running a recording
//! script, and editor detection runs on a real directory tree.
//!
//! Differences from TS, all in the test setup (the code under test is the same):
//!
//! - The global config is reached as in TS: `global_git_config_from_port(engine.config, info)`
//!   over an engine of `real_git_engine_factory` (`gitaverse-application-testing`), so the
//!   production `ConfigCli` of the git engine reads and writes the real (temporary) global config.
//! - TS recorded the launches with a node script; here it is a POSIX shell script, so the launch
//!   tests run on Unix only (TS ran them everywhere).
//! - TS shared one isolated environment across the file; each Rust test makes its own (tests
//!   run in parallel).

#![allow(
    clippy::unwrap_used,
    clippy::unnecessary_wraps,
    clippy::expect_used,
    clippy::panic,
    clippy::disallowed_methods,
    clippy::disallowed_types,
    reason = "real-machine tests: assertions, and the tests create files, scripts and directories \
              with std::fs (the crate under test still does no I/O)"
)]
#![cfg_attr(
    not(unix),
    allow(
        unused_imports,
        reason = "the launch and detection tests are Unix-only"
    )
)]

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gitaverse_adapter_os::{OsFileSystem, OsProcessSpawner, SystemClock};
use gitaverse_app_appstate::OpenTab;
use gitaverse_app_settings::SettingsWriteOptions;
use gitaverse_app_settings::{
    EditorDetector, ExternalToolsDeps, ExternalToolsService, LaunchContext, NewProfile,
    ProfileIdentity, ProfileService, ProfileServiceDeps, SettingsService, SettingsServiceDeps,
    SpawnerExternalLauncher, TabsStore, ToolKind, ToolSelection, global_git_config_from_port,
};
use gitaverse_application_testing::{
    RealGitEngineFactory, RealGitEngineOptions, real_git_engine_factory,
};
use gitaverse_git_fixtures::{CommitOptions, GitCallOptions, Repo, RepoFixture};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{
    ClockPort, DocumentStorePort, EnvPort, FileSystemPort, Platform, ProcessSpawnerPort,
};
use gitaverse_test_support::git_env::IsolatedGitEnv;
use gitaverse_testing::{FakeEnv, FakeEnvOptions, InMemoryDocumentStore};

fn run<T>(f: impl Future<Output = T>) -> T {
    smol::block_on(f)
}

fn o() -> CallOptions {
    CallOptions::default()
}

fn code<T: std::fmt::Debug>(r: Result<T>) -> ErrorCode {
    r.unwrap_err().code()
}

fn platform() -> Platform {
    if cfg!(windows) {
        Platform::Win32
    } else {
        Platform::Linux
    }
}

/// In-memory `TabsStore` with failure injection (TS `FakeTabs` of the harness).
#[derive(Default)]
struct FakeTabs {
    tabs: Mutex<Vec<OpenTab>>,
    fail_set: Mutex<Option<AppError>>,
}

impl TabsStore for FakeTabs {
    fn list(&self) -> Vec<OpenTab> {
        self.tabs.lock().unwrap().clone()
    }

    fn set<'a>(&'a self, tabs: &'a [OpenTab], _opts: &'a CallOptions) -> BoxFuture<'a, Result<()>> {
        let failure = self.fail_set.lock().unwrap().clone();
        Box::pin(async move {
            if let Some(e) = failure {
                return Err(e);
            }
            *self.tabs.lock().unwrap() = tabs.to_vec();
            Ok(())
        })
    }
}

fn settings_on(store: Arc<InMemoryDocumentStore>) -> Arc<SettingsService> {
    let settings = Arc::new(SettingsService::new(SettingsServiceDeps {
        store: store as Arc<dyn DocumentStorePort>,
        clock: Arc::new(SystemClock::new()) as Arc<dyn ClockPort>,
        platform: platform(),
        known_commands: None,
    }));
    run(settings.load(&o())).unwrap();
    settings
}

mod global_git_config_sync_through_real_git {
    use super::*;

    struct Stack {
        repo: Repo,
        profiles: ProfileService,
        tabs: Arc<FakeTabs>,
        env: IsolatedGitEnv,
        /// The real engine stack (TS `realGitEngineFactory`); disposed with the stack.
        engines: RealGitEngineFactory,
    }

    impl Drop for Stack {
        fn drop(&mut self) {
            run(self.engines.dispose());
        }
    }

    impl Stack {
        fn global(&self, key: &str) -> Option<String> {
            let r = self
                .repo
                .git_with(
                    &["config", "--global", "--get", key],
                    &GitCallOptions::expect_fail(),
                )
                .unwrap();
            (r.code == 0).then(|| {
                let text = String::from_utf8_lossy(&r.stdout).into_owned();
                text.strip_suffix('\n').unwrap_or(&text).to_owned()
            })
        }

        fn create_synced(&self, name: &str, identity: ProfileIdentity) {
            run(self.profiles.create(
                &NewProfile {
                    identity: Some(identity),
                    gitconfig_sync: Some(true),
                    ..NewProfile::named(name)
                },
                &o(),
            ))
            .unwrap();
        }

        fn switch(&self, id: &str) -> Result<()> {
            run(self.profiles.switch(id, &o())).map(|_| ())
        }
    }

    fn identity(name: &str, email: &str, key: Option<&str>) -> ProfileIdentity {
        ProfileIdentity {
            name: Some(name.to_owned()),
            email: Some(email.to_owned()),
            signing_key: key.map(str::to_owned),
        }
    }

    fn stack() -> Stack {
        let env = IsolatedGitEnv::new();
        let repo = RepoFixture::in_env(&env)
            .commit("a", CommitOptions::with_files([("a.txt", "a\n")]))
            .build()
            .unwrap();
        let engines = run(real_git_engine_factory(
            &repo,
            RealGitEngineOptions::default(),
        ))
        .unwrap();
        let engine = engines.engine();
        let info = run(engine.discovery.discover(repo.path(), &o())).unwrap();
        let store = Arc::new(InMemoryDocumentStore::new());
        let settings = settings_on(Arc::clone(&store));
        let tabs = Arc::new(FakeTabs::default());
        *tabs.tabs.lock().unwrap() = vec![OpenTab {
            repo_path: "/tmp/a".into(),
            alias: None,
            worktree_group: None,
            order: 0,
        }];
        let profiles = ProfileService::new(ProfileServiceDeps {
            store: store as Arc<dyn DocumentStorePort>,
            clock: Arc::new(SystemClock::new()),
            tabs: Arc::clone(&tabs) as Arc<dyn TabsStore>,
            settings: Some(settings),
            git_config: Some(Arc::new(global_git_config_from_port(
                Arc::clone(&engine.config),
                info,
            ))),
        });
        run(profiles.load(&o())).unwrap();
        Stack {
            repo,
            profiles,
            tabs,
            env,
            engines,
        }
    }

    /// The developer's real `~/.gitconfig`: only its size and modification time (TS
    /// `realHomeGitConfigState`), to prove the tests never write it.
    fn real_home_git_config_state() -> String {
        #[allow(
            deprecated,
            reason = "std::env::home_dir is fine for this read-only check"
        )]
        let Some(home) = std::env::home_dir() else {
            return "absent".to_owned();
        };
        match std::fs::metadata(home.join(".gitconfig")) {
            Ok(m) => format!("{:?}:{}", m.modified().ok(), m.len()),
            Err(_) => "absent".to_owned(),
        }
    }

    #[test]
    #[ignore = "real-git"]
    fn writes_user_to_the_temporary_home_only_and_never_to_the_developer_config() {
        let before = real_home_git_config_state();
        let t = stack();
        t.create_synced(
            "Work",
            identity("Ada Lovelace", "ada@work.example", Some("ABCDEF0123456789")),
        );
        t.switch("work").unwrap();
        assert_eq!(t.global("user.name").as_deref(), Some("Ada Lovelace"));
        assert_eq!(t.global("user.email").as_deref(), Some("ada@work.example"));
        assert_eq!(
            t.global("user.signingkey").as_deref(),
            Some("ABCDEF0123456789")
        );
        let file = t
            .repo
            .env()
            .get("GIT_CONFIG_GLOBAL")
            .map_or_else(|| t.env.home().join(".gitconfig"), PathBuf::from);
        assert!(
            std::fs::read_to_string(file)
                .unwrap()
                .contains("Ada Lovelace")
        );
        assert_eq!(real_home_git_config_state(), before);
    }

    #[test]
    #[ignore = "real-git"]
    fn switching_to_a_profile_without_a_signing_key_removes_it_switching_back_restores() {
        let t = stack();
        t.create_synced("A", identity("A", "a@x.org", Some("KEYA")));
        t.create_synced("B", identity("B", "b@x.org", None));
        t.switch("a").unwrap();
        assert_eq!(t.global("user.signingkey").as_deref(), Some("KEYA"));
        t.switch("b").unwrap();
        assert_eq!(t.global("user.name").as_deref(), Some("B"));
        assert_eq!(t.global("user.signingkey"), None);
        t.switch("a").unwrap();
        assert_eq!(t.global("user.signingkey").as_deref(), Some("KEYA"));
    }

    #[test]
    #[ignore = "real-git"]
    fn round_trips_awkward_values_through_real_git() {
        let t = stack();
        let names = [
            "Zoë \"Z\" O'Neil",
            "Ünï Çödé 日本語",
            "  spaced  ",
            "back\\slash",
            "hash # not comment ; semi",
            "-leading-dash",
            "a=b",
            "$(touch pwned)",
        ];
        for (i, name) in names.iter().enumerate() {
            t.create_synced(
                &format!("P{i}"),
                identity(name, &format!("p{i}@x.org"), None),
            );
            t.switch(&format!("p{i}")).unwrap();
            assert_eq!(t.global("user.name").as_deref(), Some(*name));
        }
        assert!(!t.repo.path().join("pwned").exists());
    }

    #[test]
    #[ignore = "real-git"]
    fn rolls_the_real_config_back_when_the_tabs_cannot_be_restored() {
        let t = stack();
        t.repo
            .git(&["config", "--global", "user.name", "Original"])
            .unwrap();
        t.repo
            .git(&["config", "--global", "user.email", "orig@x.org"])
            .unwrap();
        t.create_synced("Work", identity("Ada", "ada@work.example", Some("K")));
        *t.tabs.fail_set.lock().unwrap() = Some(AppError::new(
            ErrorCode::Io,
            Message::new("x", "tabs failed"),
        ));
        assert_eq!(code(t.switch("work")), ErrorCode::Io);
        assert_eq!(t.global("user.name").as_deref(), Some("Original"));
        assert_eq!(t.global("user.email").as_deref(), Some("orig@x.org"));
        assert_eq!(t.global("user.signingkey"), None);
        assert_eq!(t.profiles.active().unwrap().id, "default");
    }

    #[test]
    #[ignore = "real-git"]
    fn commits_made_after_a_sync_carry_the_synced_identity() {
        let t = stack();
        t.create_synced("Work", identity("Sync Author", "sync@work.example", None));
        t.switch("work").unwrap();
        t.repo.write_file("b.txt", "b\n").unwrap();
        t.repo.git(&["add", "b.txt"]).unwrap();
        t.repo
            .git(&["commit", "-m", "with synced identity"])
            .unwrap();
        let log = t.repo.git(&["log", "-1", "--format=%an <%ae>"]).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&log.stdout).trim(),
            "Sync Author <sync@work.example>"
        );
    }
}

#[cfg(unix)]
mod launching_external_tools_through_a_real_process {
    use super::*;

    const SCRIPT: &str = r#"out="$1"; mode="$2"; shift 2
if [ "$mode" = hang ]; then exec sleep 1000; fi
printf '%s\0' "$(pwd -P)" "${HOME-}" "$@" > "$out"
case "$mode" in exit=*) exit "${mode#exit=}" ;; esac
exit 0
"#;

    struct Recorded {
        cwd: String,
        home: String,
        args: Vec<String>,
    }

    fn recorded(out: &Path) -> Recorded {
        let text = std::fs::read_to_string(out).unwrap();
        let mut fields: Vec<String> = text.split('\0').map(str::to_owned).collect();
        assert_eq!(fields.pop().as_deref(), Some(""), "NUL-terminated");
        let args = fields.split_off(2);
        Recorded {
            cwd: fields[0].clone(),
            home: fields[1].clone(),
            args,
        }
    }

    struct Tools {
        settings: Arc<SettingsService>,
        service: ExternalToolsService,
        spawns: Arc<Mutex<usize>>,
        dir: PathBuf,
        script: PathBuf,
        env: IsolatedGitEnv,
    }

    /// Counts spawns (TS `NodeTestSpawner.specs`).
    struct CountingSpawner {
        inner: OsProcessSpawner,
        spawns: Arc<Mutex<usize>>,
    }

    impl ProcessSpawnerPort for CountingSpawner {
        fn spawn(
            &self,
            spec: &gitaverse_ports::ProcessSpec,
            opts: &CallOptions,
        ) -> Result<gitaverse_ports::ChildProcessHandle> {
            *self.spawns.lock().unwrap() += 1;
            self.inner.spawn(spec, opts)
        }
    }

    fn tools() -> Tools {
        let env = IsolatedGitEnv::new();
        let dir = env.root().join("ga-launch");
        std::fs::create_dir_all(&dir).unwrap();
        let script = dir.join("record.sh");
        std::fs::write(&script, SCRIPT).unwrap();
        let settings = settings_on(Arc::new(InMemoryDocumentStore::new()));
        let fake_env: Arc<dyn EnvPort> = Arc::new(FakeEnv::with_options(FakeEnvOptions {
            platform: Some(platform()),
            vars: env
                .env()
                .iter()
                .map(|(k, v)| (k.clone(), Some(v.clone())))
                .collect(),
            ..FakeEnvOptions::default()
        }));
        let spawns = Arc::new(Mutex::new(0));
        let spawner = Arc::new(CountingSpawner {
            inner: OsProcessSpawner::new(),
            spawns: Arc::clone(&spawns),
        });
        let launcher = Arc::new(SpawnerExternalLauncher::new(spawner, Arc::clone(&fake_env)));
        let service = ExternalToolsService::new(ExternalToolsDeps {
            settings: Arc::clone(&settings),
            launcher,
            env: fake_env,
            fs: Arc::new(OsFileSystem::new()) as Arc<dyn FileSystemPort>,
            editors: None,
        });
        Tools {
            settings,
            service,
            spawns,
            dir,
            script,
            env,
        }
    }

    impl Tools {
        fn template(&self, out: &Path, mode: &str, rest: &[&str]) -> String {
            format!(
                "\"/bin/sh\" \"{}\" \"{}\" {mode} {}",
                self.script.display(),
                out.display(),
                rest.join(" ")
            )
        }

        fn custom(&self, kind: ToolKind, template: String) {
            run(self.settings.set(
                kind.setting(),
                &ToolSelection::custom(template),
                &SettingsWriteOptions::default(),
            ))
            .unwrap();
        }
    }

    fn s(v: &str) -> Option<String> {
        Some(v.to_owned())
    }

    #[test]
    #[ignore = "real-git"]
    fn runs_the_command_template_with_exact_arguments_the_repo_as_cwd_and_no_shell_expansion() {
        let t = tools();
        let out = t.dir.join("out1.json");
        t.custom(
            ToolKind::Editor,
            t.template(&out, "ok", &["\"{file}\"", "--line={line}", "\"{repo}\""]),
        );
        let pwned = t.dir.join("pwned");
        let pwned2 = t.dir.join("pwned2");
        let nasty = t.dir.join("a b").join(format!(
            "x\"y'; touch {} $(touch {}) `id` *.txt",
            pwned.display(),
            pwned2.display()
        ));
        std::fs::create_dir_all(t.dir.join("a b")).unwrap();
        let repo_dir = t.dir.join("repo with space");
        std::fs::create_dir_all(&repo_dir).unwrap();
        let ctx = LaunchContext {
            file: s(&nasty.to_string_lossy()),
            line: Some(42),
            repo: s(&repo_dir.to_string_lossy()),
            ..LaunchContext::default()
        };
        let launched = run(t.service.launch(ToolKind::Editor, &ctx, &o())).unwrap();
        let exit = run(launched.exit);
        assert_eq!((exit.code, exit.signal), (Some(0), None));
        let r = recorded(&out);
        assert_eq!(
            r.args,
            [
                nasty.to_string_lossy().into_owned(),
                "--line=42".to_owned(),
                repo_dir.to_string_lossy().into_owned()
            ]
        );
        assert_eq!(
            std::fs::canonicalize(&r.cwd).unwrap(),
            std::fs::canonicalize(&repo_dir).unwrap()
        );
        assert!(!pwned.exists());
        assert!(!pwned2.exists());
    }

    #[test]
    #[ignore = "real-git"]
    fn the_child_gets_the_isolated_environment_not_the_developer_home() {
        let t = tools();
        let out = t.dir.join("out2.json");
        t.custom(ToolKind::Terminal, t.template(&out, "ok", &["\"{repo}\""]));
        let ctx = LaunchContext {
            repo: s(&t.dir.to_string_lossy()),
            ..LaunchContext::default()
        };
        let launched = run(t.service.launch(ToolKind::Terminal, &ctx, &o())).unwrap();
        run(launched.exit);
        assert_eq!(recorded(&out).home, t.env.home().to_string_lossy());
    }

    #[test]
    #[ignore = "real-git"]
    fn reports_the_exit_code_of_a_merge_tool() {
        let t = tools();
        let out = t.dir.join("out3.json");
        t.custom(
            ToolKind::Merge,
            t.template(
                &out,
                "exit=3",
                &["\"{local}\"", "\"{remote}\"", "\"{base}\"", "\"{merged}\""],
            ),
        );
        let ctx = LaunchContext {
            local: s("/l"),
            remote: s("/r"),
            base: s("/b"),
            merged: s("/m"),
            ..LaunchContext::default()
        };
        let r = run(t.service.launch(ToolKind::Merge, &ctx, &o())).unwrap();
        let exit = run(r.exit);
        assert_eq!((exit.code, exit.signal), (Some(3), None));
        assert_eq!(recorded(&out).args, ["/l", "/r", "/b", "/m"]);
    }

    #[test]
    #[ignore = "real-git"]
    fn a_missing_program_is_not_found() {
        let t = tools();
        t.custom(
            ToolKind::Diff,
            "/definitely/not/installed/tool \"{local}\" \"{remote}\"".to_owned(),
        );
        let ctx = LaunchContext {
            local: s("/l"),
            remote: s("/r"),
            ..LaunchContext::default()
        };
        assert_eq!(
            code(run(t.service.launch(ToolKind::Diff, &ctx, &o()))),
            ErrorCode::NotFound
        );
    }

    /// TS expected `SIGKILL` from its test spawner; the real adapter stops the process tree
    /// (`SIGTERM`, then `SIGKILL` after a grace period), so any terminating signal passes.
    #[test]
    #[ignore = "real-git"]
    fn aborting_the_signal_terminates_a_running_tool() {
        let t = tools();
        t.custom(
            ToolKind::Editor,
            t.template(&t.dir.join("unused.json"), "hang", &[]),
        );
        let opts = o();
        let ctx = LaunchContext {
            file: s("/x"),
            ..LaunchContext::default()
        };
        let r = run(t.service.launch(ToolKind::Editor, &ctx, &opts)).unwrap();
        opts.cancel.cancel();
        let exit = run(r.exit);
        assert!(exit.signal.is_some(), "{exit:?}");
    }

    #[test]
    #[ignore = "real-git"]
    fn refuses_unsafe_paths_before_spawning_anything() {
        let t = tools();
        t.custom(
            ToolKind::Editor,
            t.template(&t.dir.join("unused.json"), "ok", &["{file}"]),
        );
        for file in ["--inspect=0.0.0.0", "a\nb"] {
            let ctx = LaunchContext {
                file: s(file),
                ..LaunchContext::default()
            };
            assert_eq!(
                code(run(t.service.launch(ToolKind::Editor, &ctx, &o()))),
                ErrorCode::InvalidArgument
            );
        }
        assert_eq!(*t.spawns.lock().unwrap(), 0);
    }
}

#[cfg(unix)]
mod editor_detection_on_a_real_directory_tree {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    #[ignore = "real-git"]
    fn finds_executables_on_path_and_ignores_non_files() {
        let env = IsolatedGitEnv::new();
        let dir = env.root().join("ga-editors");
        let (bin1, bin2) = (dir.join("bin1"), dir.join("bin2"));
        std::fs::create_dir_all(&bin1).unwrap();
        std::fs::create_dir_all(&bin2).unwrap();
        std::fs::write(bin1.join("code"), "#!/bin/sh\n").unwrap();
        std::fs::set_permissions(bin1.join("code"), std::fs::Permissions::from_mode(0o755))
            .unwrap();
        std::fs::write(bin2.join("subl"), "#!/bin/sh\n").unwrap();
        std::fs::create_dir_all(bin2.join("zed")).unwrap();
        let path = format!(
            "{}:{}:{}",
            bin1.display(),
            bin2.display(),
            dir.join("missing").display()
        );
        let detector = EditorDetector::new(
            Arc::new(OsFileSystem::new()),
            Arc::new(FakeEnv::with_options(FakeEnvOptions {
                platform: Some(Platform::Linux),
                home_dir: Some(dir.clone()),
                vars: vec![("PATH".into(), Some(path))],
                ..FakeEnvOptions::default()
            })),
        );
        let found = run(detector.detect(&o())).unwrap();
        assert_eq!(
            found
                .iter()
                .map(|e| (e.id.clone(), PathBuf::from(&e.executable)))
                .collect::<Vec<_>>(),
            [
                ("vscode".to_owned(), bin1.join("code")),
                ("sublime".to_owned(), bin2.join("subl")),
            ]
        );
    }
}
