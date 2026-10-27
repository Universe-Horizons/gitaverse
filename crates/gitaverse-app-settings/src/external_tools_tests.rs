//! Port of `settings/external-tools-service.test.ts`.

use std::collections::HashSet;
use std::sync::Mutex;

use gitaverse_ports::Platform;
use gitaverse_testing::{FakeEnv, InMemoryFileSystem};
use serde_json::json;

use super::*;
use crate::model::{ToolSelection, setting};
use crate::settings_service::SettingsWriteOptions;
use crate::test_support::{
    HarnessOptions, SettingsHarness, cancelled, code, env_for, fs_for, o, run, settings_harness,
};
use Platform::{Darwin, Linux, Win32};
use ToolKind::{Diff, Editor, FileManager, Merge, Terminal};

/// TS `FakeLauncher`.
#[derive(Default)]
struct FakeLauncher {
    requests: Mutex<Vec<LaunchRequest>>,
    missing: Mutex<HashSet<String>>,
    fail_with: Mutex<Option<AppError>>,
}

impl FakeLauncher {
    fn requests(&self) -> Vec<LaunchRequest> {
        self.requests.lock().unwrap().clone()
    }

    fn executables(&self) -> Vec<String> {
        self.requests()
            .iter()
            .map(|r| r.executable.to_string_lossy().into_owned())
            .collect()
    }

    fn miss(&self, exe: &str) {
        self.missing.lock().unwrap().insert(exe.to_owned());
    }
}

impl ExternalLauncherPort for FakeLauncher {
    fn launch(&self, request: &LaunchRequest, _opts: &CallOptions) -> Result<LaunchedTool> {
        self.requests.lock().unwrap().push(request.clone());
        if let Some(e) = self.fail_with.lock().unwrap().clone() {
            return Err(e);
        }
        if self
            .missing
            .lock()
            .unwrap()
            .contains(&*request.executable.to_string_lossy())
        {
            return Err(AppError::new(
                ErrorCode::NotFound,
                Message::new("x", "not found"),
            ));
        }
        Ok(LaunchedTool {
            pid: Some(42),
            exit: Box::pin(std::future::ready(ProcessExit {
                code: Some(0),
                signal: None,
            })),
        })
    }
}

use gitaverse_ports::LaunchedTool;

struct T {
    h: SettingsHarness,
    launcher: Arc<FakeLauncher>,
    tools: ExternalToolsService,
}

impl T {
    #[allow(
        clippy::needless_pass_by_value,
        reason = "call sites read like the TS ones"
    )]
    fn select(&self, kind: ToolKind, sel: ToolSelection) {
        run(self
            .h
            .settings
            .set(kind.setting(), &sel, &SettingsWriteOptions::default()))
        .unwrap();
    }

    fn launch(&self, kind: ToolKind, ctx: &LaunchContext) -> Result<LaunchResult> {
        run(self.tools.launch(kind, ctx, &o()))
    }
}

fn make_with(platform: Platform, files: &[&str], vars: &[(&str, &str)]) -> T {
    let h = settings_harness(HarnessOptions {
        platform: Some(platform),
        ..HarnessOptions::default()
    });
    run(h.settings.load(&o())).unwrap();
    let fs = fs_for(platform, files) as Arc<dyn FileSystemPort>;
    let env = env_for(platform, vars) as Arc<dyn EnvPort>;
    let launcher = Arc::new(FakeLauncher::default());
    let editors = Arc::new(EditorDetector::new(Arc::clone(&fs), Arc::clone(&env)));
    let tools = ExternalToolsService::new(ExternalToolsDeps {
        settings: Arc::clone(&h.settings),
        launcher: Arc::clone(&launcher) as Arc<dyn ExternalLauncherPort>,
        env,
        fs,
        editors: Some(editors),
    });
    T { h, launcher, tools }
}

fn make(platform: Platform) -> T {
    make_with(platform, &[], &[("PATH", "/usr/bin")])
}

fn make_files(files: &[&str]) -> T {
    make_with(Linux, files, &[("PATH", "/usr/bin")])
}

fn win() -> T {
    make_with(Win32, &[], &[("PATH", "C:\\Windows")])
}

#[allow(
    clippy::unnecessary_wraps,
    reason = "builds the optional context fields"
)]
fn s(v: &str) -> Option<String> {
    Some(v.to_owned())
}

fn lr(local: &str, remote: &str) -> LaunchContext {
    LaunchContext {
        local: s(local),
        remote: s(remote),
        ..LaunchContext::default()
    }
}

fn file(f: &str) -> LaunchContext {
    LaunchContext {
        file: s(f),
        ..LaunchContext::default()
    }
}

fn repo(r: &str) -> LaunchContext {
    LaunchContext {
        repo: s(r),
        ..LaunchContext::default()
    }
}

fn req(executable: &str, args: &[&str], cwd: Option<&str>) -> LaunchRequest {
    LaunchRequest {
        executable: PathBuf::from(executable),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: cwd.map(PathBuf::from),
    }
}

fn cmd(executable: &str, args: &[&str], cwd: Option<&str>) -> LaunchCommand {
    LaunchCommand {
        executable: executable.to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        cwd: cwd.map(str::to_owned),
    }
}

mod presets {
    use super::*;

    #[test]
    fn lists_presets_available_on_the_platform() {
        let lin = make(Linux);
        let ids =
            |t: &T| -> Vec<&str> { t.tools.presets(Some(Diff)).iter().map(|p| p.id).collect() };
        assert!(!ids(&lin).contains(&"kaleidoscope"));
        assert!(ids(&make(Darwin)).contains(&"kaleidoscope"));
        assert!(lin.tools.presets(None).len() > 20);
        let kinds: HashSet<ToolKind> = lin.tools.presets(None).iter().map(|p| p.kind).collect();
        assert_eq!(
            kinds,
            [Diff, Merge, Editor, Terminal, FileManager]
                .into_iter()
                .collect()
        );
    }
}

mod launch_with_presets {
    use super::*;

    #[test]
    fn launches_a_diff_preset_with_local_and_remote_as_separate_arguments() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("meld"));
        let r = t
            .launch(
                Diff,
                &LaunchContext {
                    repo: s("/repo"),
                    ..lr("/tmp/a b/old.txt", "/tmp/new \"x\".txt")
                },
            )
            .unwrap();
        assert_eq!(
            t.launcher.requests(),
            vec![req(
                "meld",
                &["/tmp/a b/old.txt", "/tmp/new \"x\".txt"],
                Some("/repo")
            )]
        );
        assert_eq!((r.kind, r.preset.as_str(), r.pid), (Diff, "meld", Some(42)));
        assert_eq!(
            run(r.exit),
            ProcessExit {
                code: Some(0),
                signal: None
            }
        );
    }

    #[test]
    fn launches_a_merge_preset_with_base_and_merged() {
        let t = make(Linux);
        t.select(Merge, ToolSelection::preset("kdiff3"));
        t.launch(
            Merge,
            &LaunchContext {
                base: s("/b"),
                merged: s("/m"),
                ..lr("/l", "/r")
            },
        )
        .unwrap();
        assert_eq!(
            t.launcher.requests()[0],
            req("kdiff3", &["/b", "/l", "/r", "-o", "/m"], None)
        );
    }

    #[test]
    fn a_merge_without_a_base_is_an_invalid_argument_and_starts_nothing() {
        let t = make(Linux);
        t.select(Merge, ToolSelection::preset("meld"));
        let ctx = LaunchContext {
            merged: s("/m"),
            ..lr("/l", "/r")
        };
        assert_eq!(code(t.launch(Merge, &ctx)), ErrorCode::InvalidArgument);
        assert!(t.launcher.requests().is_empty());
    }

    #[test]
    fn diff_and_merge_with_auto_defer_to_git() {
        let t = make(Linux);
        let ctx = LaunchContext {
            base: s("/b"),
            merged: s("/m"),
            ..lr("/l", "/r")
        };
        for kind in [Diff, Merge] {
            assert_eq!(code(t.launch(kind, &ctx)), ErrorCode::Unsupported);
        }
    }

    #[test]
    fn rejects_an_unknown_preset_and_one_unavailable_on_the_platform() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("nope"));
        assert_eq!(
            code(t.launch(Diff, &lr("/l", "/r"))),
            ErrorCode::InvalidArgument
        );
        t.select(Diff, ToolSelection::preset("kaleidoscope"));
        assert_eq!(
            code(t.launch(Diff, &lr("/l", "/r"))),
            ErrorCode::Unsupported
        );
    }

    #[test]
    fn tries_the_next_candidate_when_a_program_is_not_installed() {
        let t = make(Darwin);
        t.select(Diff, ToolSelection::preset("beyond-compare"));
        t.launcher.miss("bcomp");
        let r = t.launch(Diff, &lr("/l", "/r")).unwrap();
        assert_eq!(t.launcher.executables(), ["bcomp", "bcompare"]);
        assert_eq!(r.command.executable, "bcompare");
    }

    #[test]
    fn reports_not_found_when_no_candidate_exists() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("meld"));
        t.launcher.miss("meld");
        assert_eq!(code(t.launch(Diff, &lr("/l", "/r"))), ErrorCode::NotFound);
    }

    #[test]
    fn skips_absolute_programs_that_do_not_exist_and_starts_those_that_do() {
        let t = make_with(
            Win32,
            &["C:\\Program Files\\Beyond Compare 4\\BCompare.exe"],
            &[("PATH", "C:\\Windows")],
        );
        t.select(Diff, ToolSelection::preset("beyond-compare"));
        let r = t.launch(Diff, &lr("C:\\a.txt", "C:\\b.txt")).unwrap();
        assert_eq!(
            r.command.executable,
            "C:\\Program Files\\Beyond Compare 4\\BCompare.exe"
        );
        assert_eq!(t.launcher.requests().len(), 1);

        let absent = win();
        absent.select(Diff, ToolSelection::preset("beyond-compare"));
        absent.launch(Diff, &lr("C:\\a.txt", "C:\\b.txt")).unwrap();
        assert_eq!(absent.launcher.executables(), ["BCompare.exe"]);
    }

    #[test]
    fn never_starts_a_windows_batch_file_and_says_why() {
        let t = win();
        t.select(
            Editor,
            ToolSelection::custom("\"C:\\Tools\\editor.CMD\" \"{file}\""),
        );
        let e = t.launch(Editor, &file("C:\\a & calc.txt")).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Unsupported);
        assert_eq!(e.message().key, "error.settings.tool-batch-file");
        assert!(t.launcher.requests().is_empty());

        t.select(Editor, ToolSelection::custom("tool.bat \"{file}\""));
        assert_eq!(
            code(t.launch(Editor, &file("C:\\a.txt"))),
            ErrorCode::Unsupported
        );
        assert!(t.launcher.requests().is_empty());
    }

    #[test]
    fn batch_file_names_are_ordinary_programs_on_other_platforms() {
        let t = make(Linux);
        t.select(Editor, ToolSelection::custom("run.cmd \"{file}\""));
        t.launch(Editor, &file("/a.txt")).unwrap();
        assert_eq!(t.launcher.executables(), ["run.cmd"]);
    }

    #[test]
    fn propagates_launcher_errors_other_than_not_found_immediately() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("meld"));
        *t.launcher.fail_with.lock().unwrap() =
            Some(AppError::new(ErrorCode::Io, Message::new("x", "boom")));
        assert_eq!(code(t.launch(Diff, &lr("/l", "/r"))), ErrorCode::Io);
        assert_eq!(t.launcher.requests().len(), 1);
    }

    #[test]
    fn is_cancellable() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("meld"));
        assert_eq!(
            code(run(t.tools.launch(Diff, &lr("/l", "/r"), &cancelled()))),
            ErrorCode::Cancelled
        );
        assert!(t.launcher.requests().is_empty());
    }

    #[test]
    fn refuses_option_like_paths() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("meld"));
        assert_eq!(
            code(t.launch(Diff, &lr("--help", "/r"))),
            ErrorCode::InvalidArgument
        );
        assert!(t.launcher.requests().is_empty());
    }
}

mod custom_templates {
    use super::*;

    #[test]
    fn launches_the_custom_template_of_the_app_scope() {
        let t = make(Linux);
        t.select(
            Terminal,
            ToolSelection::custom("alacritty --working-directory \"{repo}\""),
        );
        t.launch(Terminal, &repo("/work/my repo")).unwrap();
        assert_eq!(
            t.launcher.requests(),
            vec![req(
                "alacritty",
                &["--working-directory", "/work/my repo"],
                Some("/work/my repo")
            )]
        );
    }

    #[test]
    fn a_repository_override_wins_over_the_app_selection() {
        let t = make(Linux);
        t.select(Editor, ToolSelection::custom("app-editor \"{file}\""));
        run(t.h.settings.set(
            setting::TOOLS_EDITOR,
            &ToolSelection::custom("repo-editor \"{file}\""),
            &SettingsWriteOptions::repo("/work/a"),
        ))
        .unwrap();
        t.launch(
            Editor,
            &LaunchContext {
                repo: s("/work/a"),
                ..file("/work/a/x.ts")
            },
        )
        .unwrap();
        t.launch(
            Editor,
            &LaunchContext {
                repo: s("/work/b"),
                ..file("/work/b/x.ts")
            },
        )
        .unwrap();
        assert_eq!(t.launcher.executables(), ["repo-editor", "app-editor"]);
    }

    #[test]
    fn the_profile_layer_applies() {
        let t = make(Linux);
        let mut layer = serde_json::Map::new();
        layer.insert(
            "tools.fileManager".into(),
            json!({ "preset": "custom", "template": "pcmanfm \"{repo}\"" }),
        );
        t.h.settings.set_profile_layer(&layer);
        t.launch(FileManager, &repo("/r")).unwrap();
        assert_eq!(t.launcher.executables()[0], "pcmanfm");
    }

    #[test]
    fn a_template_cannot_run_a_program_chosen_by_context_values() {
        let t = make(Linux);
        let r = run(t.h.settings.set_by_key(
            "tools.editor",
            &json!({ "preset": "custom", "template": "{file} --x" }),
            &SettingsWriteOptions::default(),
        ));
        assert_eq!(code(r), ErrorCode::InvalidArgument);
    }
}

mod terminal_and_file_manager_defaults {
    use super::*;

    #[test]
    fn linux_tries_the_terminal_candidates_in_order() {
        let t = make(Linux);
        t.launcher.miss("x-terminal-emulator");
        t.launcher.miss("gnome-terminal");
        let r = t.launch(Terminal, &repo("/r")).unwrap();
        assert_eq!(r.command.executable, "konsole");
        assert_eq!(r.command.args, ["--workdir", "/r"]);
    }

    #[test]
    fn mac_os_opens_terminal_at_the_repo_windows_uses_wt() {
        let mac = make(Darwin);
        assert_eq!(
            mac.launch(Terminal, &repo("/r")).unwrap().command,
            cmd("open", &["-a", "Terminal", "/r"], Some("/r"))
        );
        let w = win();
        assert_eq!(
            w.launch(Terminal, &repo("C:\\r"))
                .unwrap()
                .command
                .executable,
            "wt.exe"
        );
    }

    #[test]
    fn file_manager() {
        let t = make(Linux);
        assert_eq!(
            t.launch(FileManager, &repo("/r")).unwrap().command,
            cmd("xdg-open", &["/r"], Some("/r"))
        );
        assert_eq!(
            code(t.launch(FileManager, &LaunchContext::default())),
            ErrorCode::InvalidArgument
        );
    }
}

mod editor_auto_detection {
    use super::*;

    #[test]
    fn uses_the_first_detected_editor_with_its_absolute_path() {
        let t = make_files(&["/usr/bin/code", "/usr/bin/subl"]);
        let r = t
            .launch(
                Editor,
                &LaunchContext {
                    line: Some(12),
                    repo: s("/r"),
                    ..file("/r/a.ts")
                },
            )
            .unwrap();
        assert_eq!(r.preset, "vscode");
        assert_eq!(
            r.command,
            cmd("/usr/bin/code", &["--goto", "/r/a.ts:12"], Some("/r"))
        );
    }

    #[test]
    fn falls_through_to_the_next_detected_editor_when_the_first_is_gone() {
        let t = make_files(&["/usr/bin/code", "/usr/bin/subl"]);
        t.launcher.miss("/usr/bin/code");
        assert_eq!(t.launch(Editor, &file("/a")).unwrap().preset, "sublime");
    }

    #[test]
    fn reports_not_found_when_no_editor_is_installed() {
        let t = make(Linux);
        assert_eq!(code(t.launch(Editor, &file("/a"))), ErrorCode::NotFound);
    }

    #[test]
    fn a_preset_choice_does_not_run_detection() {
        let t = make(Linux);
        t.select(Editor, ToolSelection::preset("zed"));
        t.launch(
            Editor,
            &LaunchContext {
                line: Some(2),
                ..file("/a")
            },
        )
        .unwrap();
        assert_eq!(t.launcher.requests()[0], req("zed", &["/a:2"], None));
    }

    #[test]
    fn auto_without_a_detector_is_an_error_not_a_crash() {
        let h = settings_harness(HarnessOptions::default());
        run(h.settings.load(&o())).unwrap();
        let tools = ExternalToolsService::new(ExternalToolsDeps {
            settings: Arc::clone(&h.settings),
            launcher: Arc::new(FakeLauncher::default()),
            env: Arc::new(FakeEnv::new()),
            fs: Arc::new(InMemoryFileSystem::new()),
            editors: None,
        });
        assert_eq!(
            code(run(tools.launch(Editor, &file("/a"), &o()))),
            ErrorCode::InvalidArgument
        );
    }

    #[test]
    fn propagates_cancellation_of_the_detection() {
        let t = make_files(&["/usr/bin/code"]);
        assert_eq!(
            code(run(t.tools.launch(Editor, &file("/a"), &cancelled()))),
            ErrorCode::Cancelled
        );
    }
}

mod resolve {
    use super::*;

    #[test]
    fn returns_every_candidate_without_starting_anything() {
        let t = make(Linux);
        t.select(Terminal, ToolSelection::preset("default-terminal"));
        let r = run(t.tools.resolve(Terminal, &repo("/r"), &o())).unwrap();
        assert_eq!(
            r.iter().map(|c| c.executable.as_str()).collect::<Vec<_>>(),
            [
                "x-terminal-emulator",
                "gnome-terminal",
                "konsole",
                "xfce4-terminal",
                "xterm"
            ]
        );
        assert!(t.launcher.requests().is_empty());
    }

    #[test]
    fn fails_on_a_context_that_does_not_fit() {
        let t = make(Linux);
        t.select(Diff, ToolSelection::preset("meld"));
        assert_eq!(
            code(run(t.tools.resolve(Diff, &LaunchContext::default(), &o()))),
            ErrorCode::InvalidArgument
        );
    }
}

mod rust_only {
    use super::*;

    #[test]
    fn a_custom_selection_without_template_finds_nothing_and_debug_is_redaction_safe() {
        let t = make(Linux);
        let mut layer = serde_json::Map::new();
        layer.insert("tools.editor".into(), json!({ "preset": "custom" }));
        t.h.settings.set_profile_layer(&layer);
        assert_eq!(code(t.launch(Editor, &file("/a"))), ErrorCode::NotFound);
        assert!(format!("{:?}", t.tools).contains("ExternalToolsService"));
        let r = {
            t.h.settings.set_profile_layer(&serde_json::Map::new());
            t.select(Editor, ToolSelection::preset("zed"));
            t.launch(Editor, &file("/a")).unwrap()
        };
        let dbg = format!("{r:?}");
        assert!(dbg.contains("LaunchResult") && dbg.contains("zed"), "{dbg}");
    }

    #[test]
    fn unknown_preset_errors_name_the_kind_and_preset() {
        let t = make(Linux);
        let long = "p".repeat(40);
        t.select(Diff, ToolSelection::preset(long));
        let e = t.launch(Diff, &lr("/l", "/r")).unwrap_err();
        assert_eq!(e.message().key, "error.settings.tool-preset");
        assert_eq!(
            e.message().param("kind"),
            Some(&gitaverse_kernel::MessageParam::Text("diff".into()))
        );
        assert_eq!(
            e.message().param("preset"),
            Some(&gitaverse_kernel::MessageParam::Text("p".repeat(40)))
        );
    }
}
