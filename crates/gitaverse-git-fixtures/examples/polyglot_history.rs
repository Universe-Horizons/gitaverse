//! Builds the architecture fixtures' shop as a real repository, for the demos of the
//! architecture view and its change over time:
//! `cargo run -p gitaverse-git-fixtures --example polyglot_history -- <dir> [--version v3]
//! [--days-ago 40,10,2]`.
//!
//! Without `--version`, the history: v1, v2 and v3 as three commits on `main` (tags `v1` and
//! `v2`), dated 40, 10 and 2 days before now, or as `--days-ago` says, so the demo has a commit
//! for "7 days ago" and one for "30 days ago" and parts of different ages. With `--version`, that
//! version alone as one commit, 2 days before now (or the first of `--days-ago`). `<dir>` must be
//! absent or empty; it stays after the example exits. Only this example reads the clock: the
//! library functions take their dates from the caller.

#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "a command-line example reports on the terminal"
)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::time::{SystemTime, UNIX_EPOCH};

use gitaverse_git_fixtures::IsolatedGitEnv;
use gitaverse_git_fixtures::arch::{polyglot_history_at, polyglot_repo_at};

const DAY: i64 = 86_400;

struct Args {
    dir: PathBuf,
    version: Option<String>,
    days_ago: Option<Vec<i64>>,
}

fn args() -> Option<Args> {
    let mut it = std::env::args().skip(1);
    let (mut dir, mut version, mut days_ago) = (None, None, None);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--version" => version = Some(it.next()?),
            "--days-ago" => {
                let list: Option<Vec<i64>> = it
                    .next()?
                    .split(',')
                    .map(|d| d.trim().parse().ok())
                    .collect();
                days_ago = Some(list?);
            }
            _ if dir.is_none() => dir = Some(PathBuf::from(a)),
            _ => return None,
        }
    }
    Some(Args {
        dir: dir?,
        version,
        days_ago,
    })
}

fn main() -> ExitCode {
    let Some(args) = args() else {
        eprintln!(
            "usage: polyglot_history <dir> [--version v1|v2|v3] [--days-ago 40,10,2]   (<dir> must be absent or empty)"
        );
        return ExitCode::from(2);
    };
    let dir = if args.dir.is_absolute() {
        args.dir
    } else {
        match std::env::current_dir() {
            Ok(cwd) => cwd.join(args.dir),
            Err(e) => {
                eprintln!("cannot read the current directory: {e}");
                return ExitCode::FAILURE;
            }
        }
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    let env = IsolatedGitEnv::new();
    let result = if let Some(version) = &args.version {
        let days = args
            .days_ago
            .as_ref()
            .and_then(|d| d.first().copied())
            .unwrap_or(2);
        polyglot_repo_at(&env, &dir, version, now - days * DAY).map(|()| {
            println!("{} ({version}, one commit)", dir.display());
        })
    } else {
        let days = args.days_ago.unwrap_or_else(|| vec![40, 10, 2]);
        let [a, b, c] = days.as_slice() else {
            eprintln!("--days-ago takes three numbers, oldest first: 40,10,2");
            return ExitCode::from(2);
        };
        polyglot_history_at(&env, &dir, [now - a * DAY, now - b * DAY, now - c * DAY]).map(|h| {
            println!("{}", dir.display());
            for (version, id) in ["v1", "v2", "v3"].iter().zip(&h.commits) {
                println!("  {version} {id}");
            }
        })
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{}", e.message().fallback);
            ExitCode::FAILURE
        }
    }
}
