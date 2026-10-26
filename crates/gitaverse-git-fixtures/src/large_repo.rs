//! Large repositories through `git fast-import`, cached by parameter hash (port of
//! `large-repo.ts`).

use std::collections::BTreeMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::Result;

use crate::bytes::SeededRandom;
use crate::dates::{DateSequence, FIXTURE_DATE_STEP_SECONDS};
use crate::env::FixtureEnv;
use crate::error::{IoContext as _, git_failed, invalid};
use crate::fs_utils::remove_tree;
use crate::git_runner::{GitRunOptions, run_git_ok, text};
use crate::hash::sha256_hex;
use crate::repo::{Repo, RepoParts, RunOptions};

/// Parameters of a generated repository.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LargeRepoOptions {
    /// Commits on the linear `main` history (at least 1).
    pub commits: u32,
    /// Extra branches besides `main`, each pointing at a pseudo-random commit of the main chain.
    pub branches: u32,
    /// Number of distinct files (at least 1); the first commit creates all of them.
    pub files: u32,
    /// Seed of the pseudo-random choices.
    pub seed: u32,
    /// Directory of the cache of generated object databases (for example `.cache/repos`).
    pub cache_dir: PathBuf,
}

impl LargeRepoOptions {
    /// Checks the parameters ([`LargeRepoGenerator::generate`] does this first).
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) when
    /// `commits` or `files` is 0.
    pub fn validate(&self) -> Result<()> {
        for (name, value) in [("commits", self.commits), ("files", self.files)] {
            if value < 1 {
                return Err(invalid(format!(
                    "{name} must be an integer >= 1, got {value}"
                )));
            }
        }
        Ok(())
    }
}

/// A generated repository and whether the cache already had it.
#[derive(Debug)]
pub struct LargeRepoResult {
    /// A fresh, writable clone.
    pub repo: Repo,
    /// True when the cache entry existed before this call.
    pub cache_hit: bool,
}

const GENERATOR_VERSION: u32 = 1;

/// Per-process counter that makes temporary and clone directory names unique.
static CLONE_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Cache key: a hash of everything that influences the generated object database (not
/// `cache_dir`). The same key as TypeScript for the same parameters.
pub fn cache_key(o: &LargeRepoOptions) -> String {
    let payload = format!(
        "[{GENERATOR_VERSION},{},{},{},{}]",
        o.commits, o.branches, o.files, o.seed
    );
    let mut key = sha256_hex(&[payload.as_bytes()]);
    key.truncate(16);
    key
}

const AUTHOR: &str = "Fixture User <fixture@example.com>";

/// A `git fast-import` script, chunk by chunk: one linear history plus branch resets,
/// deterministic by seed (the same bytes as TypeScript's `fastImportStream`).
#[derive(Debug, Clone)]
pub struct FastImportStream {
    commits: u32,
    branches: u32,
    files: u32,
    rnd: SeededRandom,
    dates: DateSequence,
    next_commit: u32,
    next_branch: u32,
}

/// The `fast-import` script for `o`, one chunk per commit and per branch.
pub fn fast_import_stream(o: &LargeRepoOptions) -> FastImportStream {
    FastImportStream {
        commits: o.commits,
        branches: o.branches,
        files: o.files,
        rnd: SeededRandom::new(o.seed),
        dates: DateSequence::new(),
        next_commit: 1,
        next_branch: 0,
    }
}

fn path_of(i: u32) -> String {
    format!("dir-{:02}/file-{i:06}.txt", i % 64)
}

impl Iterator for FastImportStream {
    type Item = String;

    fn next(&mut self) -> Option<String> {
        use std::fmt::Write as _;
        if self.next_commit <= self.commits {
            let c = self.next_commit;
            self.next_commit += 1;
            let seconds = self.dates.peek_seconds();
            self.dates.next();
            debug_assert_eq!(seconds % FIXTURE_DATE_STEP_SECONDS, 0);
            let message = format!("commit {c}\n");
            let mut out = format!("commit refs/heads/main\nmark :{c}\n");
            let _ = write!(
                out,
                "author {AUTHOR} {seconds} +0000\ncommitter {AUTHOR} {seconds} +0000\n"
            );
            let _ = write!(out, "data {}\n{message}", message.len());
            if c > 1 {
                let _ = writeln!(out, "from :{}", c - 1);
            }
            // Insertion-ordered set, as the TypeScript `Set<number>`.
            let mut touched: Vec<u32> = Vec::new();
            if c == 1 {
                touched.extend(0..self.files);
            } else {
                // The bound is re-drawn on every iteration, as in `for (k = 0; k < 1 +
                // floor(rnd() * 3); k++)`.
                let mut k = 0;
                while k < 1 + self.rnd.below(3) {
                    let i = self.rnd.below(self.files);
                    if !touched.contains(&i) {
                        touched.push(i);
                    }
                    k += 1;
                }
            }
            for i in touched {
                let content = format!("file {i} at revision {c}\n");
                let _ = write!(
                    out,
                    "M 100644 inline {}\ndata {}\n{content}",
                    path_of(i),
                    content.len()
                );
            }
            out.push('\n');
            return Some(out);
        }
        if self.next_branch < self.branches {
            let b = self.next_branch;
            self.next_branch += 1;
            let mark = 1 + self.rnd.below(self.commits);
            return Some(format!("reset refs/heads/feature-{b}\nfrom :{mark}\n\n"));
        }
        None
    }
}

fn import_into(git_dir: &Path, env: &FixtureEnv, o: &LargeRepoOptions) -> Result<()> {
    let dir = git_dir.to_string_lossy();
    run_git_ok(
        env.git(),
        &["init", "-q", "--bare", &dir],
        &GitRunOptions {
            cwd: Some(env.root()),
            ..GitRunOptions::new(env.env())
        },
    )?;
    let args = ["fast-import", "--quiet", "--done"];
    let mut child = Command::new(env.git())
        .args(args)
        .current_dir(git_dir)
        .env_clear()
        .envs(env.env())
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .ctx("spawn git fast-import in", git_dir)?;
    let stderr_reader = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = pipe.read_to_string(&mut s);
            s
        })
    });
    if let Some(mut stdin) = child.stdin.take() {
        // A write error means fast-import died; its exit status reports why.
        let mut buffer = String::new();
        for chunk in fast_import_stream(o) {
            buffer.push_str(&chunk);
            if buffer.len() >= 1 << 20 {
                if stdin.write_all(buffer.as_bytes()).is_err() {
                    break;
                }
                buffer.clear();
            }
        }
        buffer.push_str("done\n");
        let _ = stdin.write_all(buffer.as_bytes());
    }
    let status = child.wait().ctx("wait for git fast-import in", git_dir)?;
    let stderr = stderr_reader
        .and_then(|r| r.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let code = status.code().unwrap_or(128);
        return Err(git_failed(
            format!("git fast-import failed ({code}): {stderr}"),
            &args,
            code,
            &stderr,
        ));
    }
    Ok(())
}

/// Generates large repositories through `git fast-import` and caches them by parameter hash.
#[derive(Debug, Clone, Copy)]
pub struct LargeRepoGenerator;

impl LargeRepoGenerator {
    /// Returns a fresh, writable clone (all branches, `main` checked out) of the cached
    /// repository for these parameters, generating the cache entry first when it does not
    /// exist. Labels: `first` (the root commit) and `tip` (`main`).
    ///
    /// # Errors
    ///
    /// As [`Self::generate_with_info`].
    pub fn generate(options: &LargeRepoOptions, env: impl Into<FixtureEnv>) -> Result<Repo> {
        Self::generate_with_info(options, env).map(|r| r.repo)
    }

    /// Like [`Self::generate`] but also reports whether the cache already had the repository.
    /// Concurrent calls for the same parameters are safe: each imports into its own temporary
    /// directory and the first rename wins.
    ///
    /// # Errors
    ///
    /// [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument) for invalid
    /// options (checked before anything runs), [`ErrorCode::GitFailed`](gitaverse_kernel::ErrorCode::GitFailed)
    /// when git fails, [`ErrorCode::Io`](gitaverse_kernel::ErrorCode::Io) for file system
    /// errors.
    pub fn generate_with_info(
        options: &LargeRepoOptions,
        env: impl Into<FixtureEnv>,
    ) -> Result<LargeRepoResult> {
        options.validate()?;
        let env = env.into();
        let cache_dir = &options.cache_dir;
        std::fs::create_dir_all(cache_dir).ctx("create directory", cache_dir)?;
        let key = cache_key(options);
        let cached = cache_dir.join(format!("{key}.git"));
        let cache_hit = cached.join("HEAD").exists();
        let n = CLONE_COUNTER.fetch_add(1, Ordering::SeqCst) + 1;
        let unique = format!("{}-{n}", std::process::id());
        if !cache_hit {
            let tmp = cache_dir.join(format!("{key}.git.tmp-{unique}"));
            let imported = import_into(&tmp, &env, options).and_then(|()| {
                match std::fs::rename(&tmp, &cached) {
                    Ok(()) => Ok(()),
                    // A concurrent process won the race; its entry is equivalent.
                    Err(_) if cached.join("HEAD").exists() => Ok(()),
                    Err(e) => Err(e).ctx("rename into the cache", &tmp),
                }
            });
            let _ = remove_tree(&tmp);
            imported?;
        }
        let parent = env.repos_dir();
        std::fs::create_dir_all(&parent).ctx("create directory", &parent)?;
        let path = parent.join(format!("large-{key}-{unique}"));
        let cached_str = cached.to_string_lossy();
        let dot_git = path.join(".git");
        let dot_git = dot_git.to_string_lossy();
        // From here on the clone belongs to `repo`, which removes it if a later step fails.
        let mut repo = Repo::from_parts(RepoParts {
            env: env.clone(),
            path: path.clone(),
            bare: false,
            object_format: ObjectFormat::Sha1,
            labels: BTreeMap::new(),
            dates: DateSequence::new(),
            owned_dirs: Vec::new(),
            children: Vec::new(),
            remotes: BTreeMap::new(),
        });
        run_git_ok(
            env.git(),
            &["clone", "-q", "--local", "--bare", &cached_str, &dot_git],
            &GitRunOptions {
                cwd: Some(env.root()),
                ..GitRunOptions::new(env.env())
            },
        )?;
        let run = |repo: &Repo, args: &[&str]| repo.run(args, &RunOptions::default());
        run(&repo, &["config", "core.bare", "false"])?;
        run(&repo, &["reset", "-q", "--hard", "HEAD"])?;
        let first = text(&run(&repo, &["rev-list", "--max-parents=0", "main"])?);
        let tip = text(&run(&repo, &["rev-parse", "main"])?);
        repo.labels_mut().insert("first".to_owned(), first);
        repo.labels_mut().insert("tip".to_owned(), tip);
        repo.resolve_dirs()?;
        Ok(LargeRepoResult { repo, cache_hit })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::ErrorCode;

    fn base() -> LargeRepoOptions {
        LargeRepoOptions {
            commits: 20,
            branches: 3,
            files: 10,
            seed: 1,
            cache_dir: PathBuf::from("/unused"),
        }
    }

    fn stream(o: &LargeRepoOptions) -> String {
        fast_import_stream(o).collect()
    }

    fn count_lines(s: &str, pred: impl Fn(&str) -> bool) -> usize {
        s.split('\n').filter(|l| pred(l)).count()
    }

    // cacheKey

    #[test]
    fn is_stable_and_ignores_cache_dir() {
        let elsewhere = LargeRepoOptions {
            cache_dir: PathBuf::from("/elsewhere"),
            ..base()
        };
        assert_eq!(cache_key(&base()), cache_key(&elsewhere));
        let key = cache_key(&base());
        assert_eq!(key.len(), 16);
        assert!(
            key.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        );
    }

    #[test]
    fn is_the_typescript_key() {
        // cacheKey({ commits: 20, branches: 3, files: 10, seed: 1 }) in TypeScript.
        assert_eq!(cache_key(&base()), "8900efd32976d216");
        let big = LargeRepoOptions {
            commits: 300,
            branches: 7,
            files: 50,
            seed: 42,
            ..base()
        };
        assert_eq!(cache_key(&big), "675fb7630960457a");
    }

    #[test]
    fn changes_with_commits_21() {
        let o = LargeRepoOptions {
            commits: 21,
            ..base()
        };
        assert_ne!(cache_key(&o), cache_key(&base()));
    }

    #[test]
    fn changes_with_branches_4() {
        let o = LargeRepoOptions {
            branches: 4,
            ..base()
        };
        assert_ne!(cache_key(&o), cache_key(&base()));
    }

    #[test]
    fn changes_with_files_11() {
        let o = LargeRepoOptions {
            files: 11,
            ..base()
        };
        assert_ne!(cache_key(&o), cache_key(&base()));
    }

    #[test]
    fn changes_with_seed_2() {
        let o = LargeRepoOptions { seed: 2, ..base() };
        assert_ne!(cache_key(&o), cache_key(&base()));
    }

    // fastImportStream

    #[test]
    fn is_deterministic_for_a_seed_and_differs_between_seeds() {
        assert_eq!(stream(&base()), stream(&base()));
        let other = LargeRepoOptions { seed: 2, ..base() };
        assert_ne!(stream(&other), stream(&base()));
    }

    #[test]
    fn is_the_typescript_stream_byte_for_byte() {
        // Length and SHA-256 of [...fastImportStream(o)].join('') computed with the TypeScript
        // code.
        let s = stream(&base());
        assert_eq!(s.len(), 6488);
        assert_eq!(
            sha256_hex(&[s.as_bytes()]),
            "a2094498bb8c75b542e8b554be3820550084f121370b3071ca9a230723f5ff4b"
        );
        let big = LargeRepoOptions {
            commits: 300,
            branches: 7,
            files: 50,
            seed: 42,
            ..base()
        };
        let s = stream(&big);
        assert_eq!(s.len(), 97_236);
        assert_eq!(
            sha256_hex(&[s.as_bytes()]),
            "af85dd642280219a90c577fbcbb81ba5f6a79593ef9dba4dff0a9c4c2f36a291"
        );
    }

    #[test]
    fn emits_one_commit_block_per_commit_and_one_reset_per_branch() {
        let s = stream(&base());
        assert_eq!(count_lines(&s, |l| l == "commit refs/heads/main"), 20);
        let resets = count_lines(&s, |l| {
            l.strip_prefix("reset refs/heads/feature-")
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
        });
        assert_eq!(resets, 3);
    }

    #[test]
    fn the_first_commit_creates_every_file_later_commits_chain_with_from() {
        let s = stream(&base());
        assert!(count_lines(&s, |l| l.starts_with("M 100644 inline ")) >= 10 + 19);
        assert!(!s.contains("from :0\n"));
        assert!(s.contains("from :19\n"));
    }

    #[test]
    fn data_lengths_count_bytes_not_characters() {
        let o = LargeRepoOptions {
            commits: 1,
            files: 1,
            ..base()
        };
        let s = stream(&o);
        assert!(s.contains(&format!("data {}\ncommit 1\n", "commit 1\n".len())));
        // Every `data <n>` is followed by exactly n bytes and a newline-terminated record.
        let bytes = s.as_bytes();
        let mut i = 0;
        while let Some(pos) = s[i..].find("data ") {
            let start = i + pos + 5;
            let end = start + s[start..].find('\n').unwrap();
            let n: usize = s[start..end].parse().unwrap();
            let body = &bytes[end + 1..end + 1 + n];
            assert_eq!(body.last(), Some(&b'\n'));
            i = end + 1 + n;
        }
    }

    #[test]
    fn branches_point_at_existing_marks() {
        let s = stream(&base());
        for line in s.split('\n') {
            if let Some(mark) = line.strip_prefix("from :") {
                let m: u32 = mark.parse().unwrap();
                assert!((1..=20).contains(&m));
            }
        }
    }

    #[test]
    fn works_without_branches() {
        let o = LargeRepoOptions {
            branches: 0,
            ..base()
        };
        assert!(!stream(&o).contains("reset "));
    }

    // LargeRepoGenerator option validation (generate() validates before touching anything)

    #[test]
    fn rejects_commits_0() {
        let o = LargeRepoOptions {
            commits: 0,
            ..base()
        };
        let e = o.validate().unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert!(e.to_string().contains("commits"));
        let env = FixtureEnv::new("/nowhere", "/nowhere/home", "git", BTreeMap::new());
        let e = LargeRepoGenerator::generate(&o, &env).unwrap_err();
        assert!(e.to_string().contains("commits"));
    }

    #[test]
    fn rejects_files_0() {
        let o = LargeRepoOptions { files: 0, ..base() };
        let e = o.validate().unwrap_err();
        assert!(e.to_string().contains("files"));
        assert!(base().validate().is_ok());
    }
}
