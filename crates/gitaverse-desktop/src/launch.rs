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
    /// [`crate::a11y_dump::SCREENS`] (start screen, demo, palette, dialogs, a confirmation, a
    /// toast), write GPUI's accessibility tree of each (`Window::debug_a11y_tree_json`) to
    /// `file`, shut down cleanly and quit (exit code 0 when the trees were written).
    /// `cargo xtask check-a11y` runs it under `dbus-run-session` with its own AT-SPI bus and
    /// `xvfb-run`, and checks the file.
    pub dump_a11y: Option<PathBuf>,
}

impl LaunchOptions {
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
    fn the_current_directory_is_a_launch_path() {
        let options = LaunchOptions::parse(args(&["."]));
        let dirs = options.launch_dirs();
        assert_eq!(dirs.len(), 1);
        assert!(Path::new(&dirs[0]).is_absolute());
    }
}
