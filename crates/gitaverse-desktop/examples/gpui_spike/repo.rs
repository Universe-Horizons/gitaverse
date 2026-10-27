//! The synthetic history of the graph benchmark: a `git fast-import` stream with a trunk,
//! up to eight concurrent topic branches merged back with merge commits, a few long-lived
//! branches and a tag every 2,000 trunk commits. Deterministic (fixed seed), generated once
//! per directory (`.spike-ready` records the commit count).

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::stats::Rng;

const MAX_TOPICS: usize = 8;
const READY: &str = ".spike-ready";

struct Topic {
    slot: usize,
    tip: u32,
    remaining: u32,
}

/// Makes sure `dir` holds a repository with `commits` commits; returns the generation time, or
/// `None` when it already existed.
pub(crate) fn ensure_repo(dir: &Path, commits: u32) -> Result<Option<Duration>, String> {
    let ready = dir.join(READY);
    if std::fs::read_to_string(&ready).is_ok_and(|s| s.trim() == commits.to_string()) {
        return Ok(None);
    }
    let started = Instant::now();
    if dir.exists() {
        std::fs::remove_dir_all(dir).map_err(|e| format!("remove {}: {e}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("create {}: {e}", dir.display()))?;
    git(dir, &["init", "-q", "-b", "main", "."], None)?;
    let stream = fast_import_stream(commits);
    git(dir, &["fast-import", "--quiet"], Some(stream.as_bytes()))?;
    git(dir, &["commit-graph", "write", "--reachable"], None)?;
    std::fs::write(&ready, commits.to_string())
        .map_err(|e| format!("write {}: {e}", ready.display()))?;
    Ok(Some(started.elapsed()))
}

/// Runs git in `dir` without the user's or the system's configuration.
fn git(dir: &Path, args: &[&str], stdin: Option<&[u8]>) -> Result<(), String> {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("git {args:?}: {e}"))?;
    if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
        pipe.write_all(bytes)
            .map_err(|e| format!("git {args:?} stdin: {e}"))?;
    }
    let out = child
        .wait_with_output()
        .map_err(|e| format!("git {args:?}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        ))
    }
}

struct Writer {
    out: String,
    mark: u32,
    time: i64,
    rng: Rng,
}

impl Writer {
    fn commit(
        &mut self,
        branch: &str,
        from: Option<u32>,
        merge: Option<u32>,
        subject: &str,
    ) -> u32 {
        self.mark += 1;
        self.time += 60 + i64::try_from(self.rng.below(600)).unwrap_or(0);
        let dev = self.rng.below(40);
        let m = self.mark;
        let _ = writeln!(self.out, "commit refs/heads/{branch}\nmark :{m}");
        for role in ["author", "committer"] {
            let _ = writeln!(
                self.out,
                "{role} Developer {dev} <dev{dev}@example.com> {} +0000",
                self.time
            );
        }
        let msg = format!("{subject} (#{m})\n");
        let _ = write!(self.out, "data {}\n{msg}", msg.len());
        if let Some(p) = from {
            let _ = writeln!(self.out, "from :{p}");
        }
        if let Some(q) = merge {
            let _ = writeln!(self.out, "merge :{q}");
        }
        self.out.push('\n');
        m
    }
}

const VERBS: [&str; 8] = [
    "Fix", "Add", "Refactor", "Speed up", "Document", "Remove", "Rename", "Test",
];
const NOUNS: [&str; 8] = [
    "lane layout",
    "status parser",
    "diff view",
    "remote fetch",
    "keyboard map",
    "theme tokens",
    "rebase journal",
    "blame cache",
];

fn fast_import_stream(commits: u32) -> String {
    let mut w = Writer {
        out: String::with_capacity(commits as usize * 190),
        mark: 0,
        time: 1_600_000_000,
        rng: Rng::new(0x5eed_0006),
    };
    let mut free: Vec<usize> = (0..MAX_TOPICS).rev().collect();
    let mut topics: Vec<Topic> = Vec::new();
    let mut main = w.commit("main", None, None, "Initial commit");
    let mut trunk_count = 1u32;
    while w.mark < commits {
        let roll = w.rng.below(100);
        let subject = format!(
            "{} {}",
            VERBS.get(w.rng.below(8) as usize).copied().unwrap_or("Fix"),
            NOUNS
                .get(w.rng.below(8) as usize)
                .copied()
                .unwrap_or("graph")
        );
        if roll < 7 && !free.is_empty() {
            let slot = free.pop().unwrap_or(0);
            // One topic in twenty is a long-lived branch (a release or a big feature).
            let remaining = if w.rng.below(20) == 0 {
                400 + w.rng.below(2_500)
            } else {
                1 + w.rng.below(40)
            } as u32;
            let tip = w.commit(&format!("topic/{slot}"), Some(main), None, &subject);
            topics.push(Topic {
                slot,
                tip,
                remaining,
            });
        } else if roll < 68 && !topics.is_empty() {
            let i = w.rng.below(topics.len() as u64) as usize;
            let Some(t) = topics.get_mut(i) else { continue };
            t.tip = w.commit(&format!("topic/{}", t.slot), Some(t.tip), None, &subject);
            t.remaining = t.remaining.saturating_sub(1);
            if t.remaining == 0 {
                let done = topics.swap_remove(i);
                let msg = format!("Merge branch 'topic/{}'", done.slot);
                main = w.commit("main", Some(main), Some(done.tip), &msg);
                trunk_count += 1;
                free.push(done.slot);
            }
        } else {
            main = w.commit("main", Some(main), None, &subject);
            trunk_count += 1;
            if trunk_count.is_multiple_of(2_000) {
                let _ = writeln!(
                    w.out,
                    "reset refs/tags/v{}\nfrom :{main}\n",
                    trunk_count / 2_000
                );
            }
        }
    }
    w.out
}
