//! Builds a folder full of repositories for a demo of the scan of repositories in a folder
//! (F-195): `cargo run -p gitaverse-git-fixtures --example workspace_folder -- <dir>`.
//!
//! `<dir>` must be absent or empty. The repositories are made in an isolated git environment
//! (pinned identity and dates, no global or system configuration), and the folder stays after
//! the example exits; the path is printed.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line example reports on the terminal"
)]

use std::path::PathBuf;
use std::process::ExitCode;

use gitaverse_git_fixtures::{IsolatedGitEnv, workspace_folder};

fn main() -> ExitCode {
    let mut args = std::env::args_os().skip(1);
    let (Some(dir), None) = (args.next(), args.next()) else {
        eprintln!("usage: workspace_folder <dir>   (<dir> must be absent or empty)");
        return ExitCode::from(2);
    };
    let dir = PathBuf::from(dir);
    let dir = if dir.is_absolute() {
        dir
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(dir),
            Err(e) => {
                eprintln!("cannot read the current directory: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let env = IsolatedGitEnv::new();
    match workspace_folder(&env, &dir) {
        Ok(folder) => {
            println!("{}", folder.root.display());
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("{}", e.message().fallback);
            ExitCode::FAILURE
        }
    }
}
