//! The command line: `gitaverse [--smoke-test] [--dump-a11y <file>] [<folder>...]` (TS
//! `electron/main.ts` `launchPaths`, which read `process.argv`).

use std::path::{Component, Path, PathBuf};

/// The accessibility dump flag (see [`LaunchOptions::dump_a11y`]).
const DUMP_A11Y: &str = "--dump-a11y";

/// The command line (TS: the paths `electron/main.ts` read from `process.argv`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LaunchOptions {
    /// Folders to open as tabs, as given.
    pub paths: Vec<String>,
    /// `--smoke-test`: open the window, wait for the first frame, shut down cleanly and quit
    /// (exit code 0 when a frame was drawn). The local Linux gate (docs/infrastructure/ci-cd.md)
    /// runs it under `xvfb-run`.
    pub smoke_test: bool,
    /// `--dump-a11y <file>` (or `--dump-a11y=<file>`): once an assistive technology has
    /// activated accessibility and the window settled, walk the screens of
    /// [`crate::a11y_dump::SCREENS`] (start screen, a folder opening, demo, palette, dialogs, a
    /// confirmation, a toast), write GPUI's accessibility tree of each (`Window::debug_a11y_tree_json`) to
    /// `file`, shut down cleanly and quit (exit code 0 when the trees were written).
    /// `cargo xtask check-a11y` runs it under `dbus-run-session` with its own AT-SPI bus and
    /// `xvfb-run`, and checks the file.
    pub dump_a11y: Option<PathBuf>,
    /// The test-only knobs of `cargo xtask measure-memory`, read from the environment
    /// ([`with_memory_env`](Self::with_memory_env)); all off in normal use.
    pub memory: MemoryKnobs,
    /// [`NO_RESTORE_ENV`] is set: start without the saved session and save none
    /// ([`with_session_env`](Self::with_session_env)).
    pub no_restore: bool,
    /// [`REDUCE_MOTION_ENV`] decides whether to reduce motion instead of the system
    /// ([`with_motion_env`](Self::with_motion_env)); `None` follows the system.
    pub reduce_motion: Option<bool>,
}

/// `GITAVERSE_NO_RESTORE=1`: start without reopening the saved tabs, window and layout, and
/// save none (F-020).
pub const NO_RESTORE_ENV: &str = "GITAVERSE_NO_RESTORE";

/// `GITAVERSE_REDUCE_MOTION=1` (or `0`): reduce motion (or not) whatever the system asks, which
/// is then not asked (tests, demos and screenshots; ui-spec.md section 15.7).
pub const REDUCE_MOTION_ENV: &str = "GITAVERSE_REDUCE_MOTION";

/// Reads a [`REDUCE_MOTION_ENV`] value: `1` asks for reduced motion, `0` for motion; anything
/// else (or nothing) leaves it to the system.
pub fn reduce_motion_env(value: Option<&str>) -> Option<bool> {
    match value.map(str::trim) {
        Some("1") => Some(true),
        Some("0") => Some(false),
        _ => None,
    }
}

/// `GITAVERSE_MEMORY_HISTORY_LIMIT`: commits loaded when a repository opens.
pub const HISTORY_LIMIT_ENV: &str = "GITAVERSE_MEMORY_HISTORY_LIMIT";
/// `GITAVERSE_MEMORY_SCRIPT`: the steps [`crate::memory_script`] drives.
pub const SCRIPT_ENV: &str = "GITAVERSE_MEMORY_SCRIPT";
/// `GITAVERSE_MEMORY_SYNC`: the file the script reports its steps to (and `<file>.go`, which
/// lets it go on).
pub const SYNC_ENV: &str = "GITAVERSE_MEMORY_SYNC";

/// The test-only knobs of `cargo xtask measure-memory` (docs/documentation/testing.md, "Memory
/// scenarios"), so a scenario reaches a state without clicking through the window.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MemoryKnobs {
    /// Commits loaded when a repository opens instead of the 600 of `DEFAULT_LIMIT`.
    pub history_limit: Option<usize>,
    /// The steps to drive once the launch folders are open; needs [`sync`](Self::sync).
    pub script: Option<MemoryScript>,
    /// Where the script reports its steps.
    pub sync: Option<PathBuf>,
}

/// What [`crate::memory_script`] does once every launch folder is open. Each step is reported
/// to the sync file, and the script waits for the measurement before the next one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemoryScript {
    /// `ready`: report that the folders are open, nothing else.
    Ready,
    /// `refresh`: then report the first refresh that changes the working copy.
    Refresh,
    /// `select:<path>,<path>...`: select each working-copy file in turn and report its loaded
    /// diff.
    Select(Vec<String>),
    /// `cycle:<n>`: close the repository's tab and open it again, `n` times.
    Cycle(u32),
    /// `visit-tabs`: show every tab once, then the first again.
    VisitTabs,
}

impl MemoryScript {
    /// Reads a [`SCRIPT_ENV`] value; `None` when it is not one of the forms above.
    pub fn parse(text: &str) -> Option<Self> {
        match text.split_once(':') {
            None if text == "ready" => Some(Self::Ready),
            None if text == "refresh" => Some(Self::Refresh),
            None if text == "visit-tabs" => Some(Self::VisitTabs),
            Some(("select", paths)) => {
                let paths: Vec<String> = paths
                    .split(',')
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned)
                    .collect();
                (!paths.is_empty()).then_some(Self::Select(paths))
            }
            Some(("cycle", n)) => n.parse().ok().filter(|n| *n > 0).map(Self::Cycle),
            _ => None,
        }
    }
}

impl LaunchOptions {
    /// Adds the [`MemoryKnobs`] that `env` holds (malformed values are ignored).
    #[must_use]
    pub fn with_memory_env(mut self, env: &dyn Fn(&str) -> Option<String>) -> Self {
        self.memory = MemoryKnobs {
            history_limit: env(HISTORY_LIMIT_ENV)
                .and_then(|v| v.parse().ok())
                .filter(|n| *n > 0),
            script: env(SCRIPT_ENV).and_then(|v| MemoryScript::parse(&v)),
            sync: env(SYNC_ENV).filter(|v| !v.is_empty()).map(PathBuf::from),
        };
        self
    }

    /// Reads [`NO_RESTORE_ENV`] from `env` (`1`, or any value but `0` and empty).
    #[must_use]
    pub fn with_session_env(mut self, env: &dyn Fn(&str) -> Option<String>) -> Self {
        self.no_restore = env(NO_RESTORE_ENV).is_some_and(|v| !v.is_empty() && v != "0");
        self
    }

    /// Reads [`REDUCE_MOTION_ENV`] from `env` ([`reduce_motion_env`]).
    #[must_use]
    pub fn with_motion_env(mut self, env: &dyn Fn(&str) -> Option<String>) -> Self {
        self.reduce_motion = reduce_motion_env(env(REDUCE_MOTION_ENV).as_deref());
        self
    }

    /// Whether the window reopens the saved session and saves it (F-020): not for the smoke
    /// test, the accessibility dump and memory runs (a session saved by one run would change the
    /// next run's screens), nor with [`NO_RESTORE_ENV`].
    pub fn session_enabled(&self) -> bool {
        !(self.smoke_test
            || self.dump_a11y.is_some()
            || self.memory.script.is_some()
            || self.no_restore)
    }

    /// Reads the arguments after the program name. Other options (anything starting with `-`)
    /// are ignored, as TS ignored them.
    pub fn parse(args: impl IntoIterator<Item = String>) -> Self {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            if arg == "--smoke-test" {
                options.smoke_test = true;
            } else if arg == DUMP_A11Y {
                // The file is the next argument (a missing one leaves the flag off).
                options.dump_a11y = args.next().map(PathBuf::from);
            } else if let Some(file) = arg
                .strip_prefix(DUMP_A11Y)
                .and_then(|r| r.strip_prefix('='))
            {
                options.dump_a11y = (!file.is_empty()).then(|| PathBuf::from(file));
            } else if !arg.starts_with('-') {
                options.paths.push(arg);
            }
        }
        options
    }

    /// The folders to open: each path made absolute against the current directory and
    /// normalised (TS `path.resolve`), keeping only directories (TS `statSync(p).isDirectory()`).
    pub fn launch_dirs(&self) -> Vec<String> {
        let Ok(cwd) = std::env::current_dir() else {
            return Vec::new();
        };
        self.launch_dirs_from(&cwd, &|p| p.is_dir())
    }

    /// [`launch_dirs`](Self::launch_dirs) against `cwd`, with `is_dir` telling directories.
    pub(crate) fn launch_dirs_from(
        &self,
        cwd: &Path,
        is_dir: &dyn Fn(&Path) -> bool,
    ) -> Vec<String> {
        self.paths
            .iter()
            .map(|p| resolve(cwd, Path::new(p)))
            .filter(|p| is_dir(p))
            .map(|p| p.to_string_lossy().into_owned())
            .collect()
    }
}

/// `path` against `cwd`, with `.` and `..` resolved lexically (TS `path.resolve`).
fn resolve(cwd: &Path, path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.join(path)
    };
    let mut out = PathBuf::new();
    for part in joined.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                // `..` at the root stays at the root.
                if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_)) | None
                ) {
                    out.pop();
                }
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|a| (*a).to_owned()).collect()
    }

    #[test]
    fn folders_and_the_smoke_flag_are_read_in_any_order() {
        let options =
            LaunchOptions::parse(args(&["/a", "--smoke-test", "rel/b", "--verbose", "-x"]));
        assert_eq!(options.paths, vec!["/a", "rel/b"]);
        assert!(options.smoke_test);
        assert_eq!(LaunchOptions::parse(Vec::new()), LaunchOptions::default());
    }

    #[cfg(unix)]
    #[test]
    fn launch_paths_are_absolute_normalised_directories() {
        let options = LaunchOptions::parse(args(&[
            "shop",
            "./code/../shop",
            "/home/ana/notes.txt",
            "/home/ana/code/",
            "../../../..",
        ]));
        let dirs = options.launch_dirs_from(Path::new("/home/ana"), &|p| {
            p != Path::new("/home/ana/notes.txt")
        });
        assert_eq!(
            dirs,
            ["/home/ana/shop", "/home/ana/shop", "/home/ana/code", "/"]
        );
    }

    #[test]
    fn the_accessibility_dump_takes_a_file() {
        let options = LaunchOptions::parse(args(&["--dump-a11y", "/tmp/tree.json", "/repo"]));
        assert_eq!(options.dump_a11y, Some(PathBuf::from("/tmp/tree.json")));
        assert_eq!(options.paths, vec!["/repo"]);
        let options = LaunchOptions::parse(args(&["--dump-a11y=out.json"]));
        assert_eq!(options.dump_a11y, Some(PathBuf::from("out.json")));
        assert_eq!(options.paths, Vec::<String>::new());
        // Without a file the flag is off, and the next folder is not taken for one.
        assert_eq!(LaunchOptions::parse(args(&["--dump-a11y"])).dump_a11y, None);
        assert_eq!(
            LaunchOptions::parse(args(&["--dump-a11y="])).dump_a11y,
            None
        );
    }

    #[test]
    fn the_memory_knobs_come_from_the_environment() {
        let env = |key: &str| match key {
            HISTORY_LIMIT_ENV => Some("100000".to_owned()),
            SCRIPT_ENV => Some("select:big.txt,small.txt".to_owned()),
            SYNC_ENV => Some("/tmp/sync".to_owned()),
            _ => None,
        };
        let options = LaunchOptions::parse(args(&["/repo"])).with_memory_env(&env);
        assert_eq!(
            options.memory,
            MemoryKnobs {
                history_limit: Some(100_000),
                script: Some(MemoryScript::Select(vec![
                    "big.txt".to_owned(),
                    "small.txt".to_owned()
                ])),
                sync: Some(PathBuf::from("/tmp/sync")),
            }
        );
        // Unset or malformed knobs are off.
        let off = LaunchOptions::parse(Vec::new()).with_memory_env(&|_| None);
        assert_eq!(off, LaunchOptions::default());
        let bad = |key: &str| (key != SYNC_ENV).then(|| "0".to_owned());
        assert_eq!(
            LaunchOptions::default().with_memory_env(&bad).memory,
            MemoryKnobs::default()
        );
        for (text, script) in [
            ("ready", Some(MemoryScript::Ready)),
            ("refresh", Some(MemoryScript::Refresh)),
            ("visit-tabs", Some(MemoryScript::VisitTabs)),
            ("cycle:10", Some(MemoryScript::Cycle(10))),
            ("cycle:0", None),
            ("cycle:x", None),
            ("select:", None),
            ("dance", None),
        ] {
            assert_eq!(MemoryScript::parse(text), script, "{text}");
        }
    }

    #[test]
    fn the_session_is_off_for_the_smoke_test_the_dump_memory_runs_and_no_restore() {
        assert!(LaunchOptions::parse(args(&["/repo"])).session_enabled());
        assert!(!LaunchOptions::parse(args(&["--smoke-test"])).session_enabled());
        assert!(!LaunchOptions::parse(args(&["--dump-a11y", "/tmp/t.json"])).session_enabled());
        let memory = |key: &str| (key == SCRIPT_ENV).then(|| "ready".to_owned());
        assert!(
            !LaunchOptions::default()
                .with_memory_env(&memory)
                .session_enabled()
        );
        let no_restore = |key: &str| (key == NO_RESTORE_ENV).then(|| "1".to_owned());
        let off = LaunchOptions::default().with_session_env(&no_restore);
        assert!(off.no_restore);
        assert!(!off.session_enabled());
        let zero = |key: &str| (key == NO_RESTORE_ENV).then(|| "0".to_owned());
        assert!(
            LaunchOptions::default()
                .with_session_env(&zero)
                .session_enabled()
        );
    }

    #[test]
    fn the_reduce_motion_switch_reads_one_and_zero_and_ignores_anything_else() {
        assert_eq!(reduce_motion_env(Some("1")), Some(true));
        assert_eq!(reduce_motion_env(Some("0")), Some(false));
        assert_eq!(reduce_motion_env(Some(" 1\n")), Some(true));
        for other in ["", "yes", "true", "2", "on", "01"] {
            assert_eq!(reduce_motion_env(Some(other)), None, "{other:?}");
        }
        assert_eq!(reduce_motion_env(None), None);
        let on = |key: &str| (key == REDUCE_MOTION_ENV).then(|| "1".to_owned());
        assert_eq!(
            LaunchOptions::default().with_motion_env(&on).reduce_motion,
            Some(true)
        );
        let unset = |_: &str| None;
        assert_eq!(
            LaunchOptions::default()
                .with_motion_env(&unset)
                .reduce_motion,
            None
        );
    }

    #[test]
    fn the_current_directory_is_a_launch_path() {
        let options = LaunchOptions::parse(args(&["."]));
        let dirs = options.launch_dirs();
        assert_eq!(dirs.len(), 1);
        assert!(Path::new(&dirs[0]).is_absolute());
    }
}
