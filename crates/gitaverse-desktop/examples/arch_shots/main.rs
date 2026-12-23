//! The capture harness of the Architecture view and of the commit graph: pictures of the desktop
//! window drawn off screen, one PNG per state, and `index.html` beside them (a review
//! aid; it judges nothing unless `--check`).
//!
//! ```text
//! cargo run -p gitaverse-desktop --example arch_shots -- --out <folder> [--model <architecture.json>]
//!   [--root <source tree>] [--mock <folder>] [--only <name prefix>]... [--size <W>x<H>] [--check]
//! cargo run -p gitaverse-desktop --example arch_shots -- --list
//! ```
//!
//! The desktop window (`DesktopWindow` inside GPUI Kit's `Root`, as `gitaverse_desktop::run`
//! opens it) is drawn by GPUI's `HeadlessAppContext`: the test platform with the real Core Text
//! system (`gpui_apple::AppleTextSystem`) and the Metal headless renderer of
//! `gpui_platform::current_headless_renderer`, which renders a frame's scene to an image without
//! presenting it. No window server is asked, so it works with the screen locked or asleep, and
//! nothing reaches the screen, the pointer or the keyboard: the clicks, the pointer moves and
//! the scrolling are handed to the off-screen window object (`Window::dispatch_event`). The window has
//! the app's default size (`WINDOW_SIZE`) at scale factor 2, the app's assets and fonts, and the
//! built-in demo repository, whose model holds all ten kinds, a baseline and ages. Each state is
//! set through the store's own actions (the ones the pointer and the keys call) on a fake clock,
//! then every glide, transition, pulse and fade ends, unless the state is a moment of an
//! animation. `--list` prints the table of states.
//!
//! Options:
//!
//! - `--out <folder>`: where the pictures and `index.html` go (created when missing).
//! - `--model <architecture.json>`: adds the pictures of that saved model (for example the one
//!   the `discover` example of `gitaverse-arch-detect` writes for this repository), served by a
//!   fake bridge as the discovery of a repository named `gitaverse`. With another repository's
//!   model, the states of Gitaverse's own parts that it does not have (a component to select,
//!   the part `gitaverse`) are skipped, each said in one line.
//! - `--root <source tree>`: where that model's cited lines are read (default: this workspace).
//! - `--mock <folder>`: the approved mock's pictures, copied into `<out>/mock/` and shown beside
//!   the captures of the same states.
//! - `--only <name prefix>` (repeatable): only the states whose names start so.
//! - `--size <W>x<H>`: the whole set at that window size (names end with `-<W>x<H>`); the
//!   pictures at 1728 x 1117 are left out.
//! - `--check`: runs the registered checks (`checks.rs`), one line each, and exits with 1 when
//!   one fails.
//!
//! `measure.rs` gives the checks two tools: the window bounds of an element by its debug
//! selector in a named state (a second, `TestAppContext`, window with the same text system and
//! size, since the off-screen one records no bounds), and the mean colour of a rectangle of a
//! picture.
//!
//! macOS only: elsewhere it prints one line and returns.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::print_stdout,
    clippy::print_stderr,
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss,
    reason = "a command-line example: it reports on the terminal, a broken step is a bug of the \
              harness to stop at, and picture geometry converts points to pixels"
)]

#[cfg(target_os = "macos")]
mod checks;
#[cfg(target_os = "macos")]
mod driver;
#[cfg(target_os = "macos")]
mod fixtures;
#[cfg(target_os = "macos")]
mod garden;
#[cfg(target_os = "macos")]
mod index;
#[cfg(target_os = "macos")]
mod measure;
#[cfg(target_os = "macos")]
mod run;
#[cfg(target_os = "macos")]
mod scenes;
#[cfg(target_os = "macos")]
mod table;
#[cfg(all(test, target_os = "macos"))]
mod tests;

#[cfg(not(target_os = "macos"))]
fn main() {
    println!("arch_shots draws with Core Text and Metal: it runs on macOS only");
}

#[cfg(target_os = "macos")]
fn main() -> std::process::ExitCode {
    harness::main()
}

#[cfg(target_os = "macos")]
mod harness {
    use std::cell::RefCell;
    use std::path::{Path, PathBuf};
    use std::process::{Command, ExitCode};
    use std::rc::Rc;
    use std::sync::Arc;
    use std::time::Instant;

    use gitaverse_ui_model::architecture::ArchDocument;

    use crate::driver::Shots;
    use crate::run::{Config, Mode, Run};
    use crate::table::Group;
    use crate::{checks, index, scenes};

    /// The command line.
    struct Args {
        out: Option<PathBuf>,
        model: Option<PathBuf>,
        root: Option<PathBuf>,
        mock: Option<PathBuf>,
        only: Vec<String>,
        list: bool,
        size: Option<(f32, f32)>,
        check: bool,
    }

    fn parse() -> Result<Args, String> {
        let mut a = Args {
            out: None,
            model: None,
            root: None,
            mock: None,
            only: Vec::new(),
            list: false,
            size: None,
            check: false,
        };
        let mut it = std::env::args_os().skip(1);
        while let Some(flag) = it.next() {
            let flag = flag.to_string_lossy().into_owned();
            let mut value = || it.next().ok_or_else(|| format!("{flag} needs a value"));
            match flag.as_str() {
                "--out" => a.out = Some(value()?.into()),
                "--model" => a.model = Some(value()?.into()),
                "--root" => a.root = Some(value()?.into()),
                "--mock" => a.mock = Some(value()?.into()),
                "--only" => a.only.push(value()?.to_string_lossy().into_owned()),
                "--size" => a.size = Some(size(&value()?.to_string_lossy())?),
                "--list" => a.list = true,
                "--check" => a.check = true,
                other => return Err(format!("unknown option {other}")),
            }
        }
        if a.out.is_none() && !a.list {
            return Err("--out <folder> is required".to_owned());
        }
        Ok(a)
    }

    /// `<W>x<H>` in points.
    fn size(text: &str) -> Result<(f32, f32), String> {
        let bad = || format!("--size takes <W>x<H>, not {text}");
        let (w, h) = text.split_once('x').ok_or_else(bad)?;
        let w: u32 = w.parse().map_err(|_| bad())?;
        let h: u32 = h.parse().map_err(|_| bad())?;
        if w < 400 || h < 300 {
            return Err(format!("--size {text} is smaller than a usable window"));
        }
        Ok((w as f32, h as f32))
    }

    /// This workspace.
    fn workspace() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
    }

    /// The commit drawn, and whether the tree had changes.
    fn commit() -> String {
        let git = |args: &[&str]| {
            Command::new("git")
                .arg("-C")
                .arg(workspace())
                .args(args)
                .output()
                .ok()
                .filter(|o| o.status.success())
                .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_owned())
        };
        let Some(head) = git(&["log", "-1", "--format=%h (%s)"]) else {
            return "an unknown commit".to_owned();
        };
        let changed = git(&["status", "--porcelain"]).is_some_and(|s| !s.is_empty());
        if changed {
            format!("commit {head} with uncommitted changes")
        } else {
            format!("commit {head}")
        }
    }

    /// Copies the mock's pictures into `<out>/mock/`.
    fn copy_mock(from: &Path, out: &Path) -> std::io::Result<usize> {
        let to = out.join("mock");
        std::fs::create_dir_all(&to)?;
        let mut n = 0;
        for entry in std::fs::read_dir(from)? {
            let path = entry?.path();
            if path.extension().is_some_and(|e| e == "png")
                && let Some(name) = path.file_name()
            {
                std::fs::copy(&path, to.join(name))?;
                n += 1;
            }
        }
        Ok(n)
    }

    fn list(cfg: &Config) {
        for group in Group::ALL {
            let states: Vec<_> = cfg
                .states()
                .into_iter()
                .filter(|s| s.group == group)
                .collect();
            if states.is_empty() {
                continue;
            }
            println!("# {}", group.title());
            for s in states {
                let mock = s.mock.map(|m| format!(" [beside {m}]")).unwrap_or_default();
                println!(
                    "{:<46} {} (zoom: {}){mock}",
                    cfg.file_name(s),
                    s.what,
                    s.zoom.words()
                );
            }
        }
    }

    pub(crate) fn main() -> ExitCode {
        let args = match parse() {
            Ok(a) => a,
            Err(e) => {
                eprintln!("arch_shots: {e}");
                return ExitCode::from(2);
            }
        };
        let model = args.model.as_ref().map(|path| {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            Arc::new(
                ArchDocument::from_json(&text)
                    .unwrap_or_else(|e| panic!("{}: {e:?}", path.display())),
            )
        });
        let cfg = Config {
            size: args.size,
            model,
            root: args.root.clone().unwrap_or_else(workspace),
            only: args.only.clone(),
        };
        if args.list {
            list(&cfg);
            return ExitCode::SUCCESS;
        }
        let out = args.out.clone().unwrap();
        std::fs::create_dir_all(&out).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
        let started = Instant::now();
        let run = Rc::new(Run {
            cfg: cfg.clone(),
            mode: Mode::Capture(out.clone()),
            captures: RefCell::new(Vec::new()),
        });
        for scene in cfg.scenes() {
            scenes::run::<Shots>(&run, scene);
        }
        let mock = match &args.mock {
            Some(from) => {
                let n = copy_mock(from, &out).unwrap_or_else(|e| panic!("{}: {e}", from.display()));
                println!(
                    "copied {n} mock pictures into {}",
                    out.join("mock").display()
                );
                true
            }
            None => false,
        };
        let captures = run.captures.borrow();
        index::write(&out, &cfg, &captures, &commit(), mock)
            .unwrap_or_else(|e| panic!("index.html: {e}"));
        println!(
            "{} pictures and {} in {:.1} s",
            captures.len(),
            out.join("index.html").display(),
            started.elapsed().as_secs_f64()
        );
        if args.check && !checks::run_all(&cfg, &captures) {
            return ExitCode::FAILURE;
        }
        ExitCode::SUCCESS
    }
}
