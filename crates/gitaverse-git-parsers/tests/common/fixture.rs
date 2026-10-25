//! The subset of the `RepoFixture` builder and scenario catalogue of `packages/git-fixtures`
//! (`builder.ts`, `repo.ts`, `scenarios.ts`) that the parser tests use, on top of
//! `gitaverse_test_support::git_env::IsolatedGitEnv`.
//!
//! Every step runs with the next counter date of the repository's own date sequence and
//! `GIT_LITERAL_PATHSPECS=1`, exactly as in TypeScript, so object ids match the recorded golden
//! corpus. Moves into `gitaverse-git-fixtures` (wave 2), see this crate's `PARITY.md`.

use std::collections::BTreeMap;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicUsize, Ordering};

use gitaverse_test_support::git_env::{
    FIXTURE_DATE_STEP_SECONDS, FIXTURE_EPOCH_SECONDS, GitRun, IsolatedGitEnv, format_fixture_date,
};

/// Runs git with exactly the isolated environment plus `extra`.
pub fn run_git(
    env: &IsolatedGitEnv,
    cwd: &Path,
    args: &[&str],
    stdin: Option<&[u8]>,
    extra: &[(&str, &str)],
) -> GitRun {
    let mut cmd = env.command(cwd);
    cmd.envs(extra.iter().copied())
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().expect("spawn git");
    if let Some(mut pipe) = child.stdin.take() {
        // A hook or an early exit can close stdin first; that is not an error here.
        let _ = pipe.write_all(stdin.unwrap_or_default());
    }
    let out = child.wait_with_output().expect("wait for git");
    GitRun {
        stdout: out.stdout,
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        code: out.status.code().unwrap_or(-1),
    }
}

/// `text()` of the TS runner: stdout without one trailing (CR)LF.
pub fn text(r: &GitRun) -> String {
    let s = String::from_utf8_lossy(&r.stdout).into_owned();
    let s = s.strip_suffix('\n').unwrap_or(&s);
    s.strip_suffix('\r').unwrap_or(s).to_owned()
}

/// Options of [`Repo::git`].
#[derive(Debug, Default, Clone, Copy)]
pub struct GitOpts<'a> {
    pub cwd: Option<&'a Path>,
    pub stdin: Option<&'a [u8]>,
    pub expect_fail: bool,
}

/// A built repository.
#[derive(Debug)]
pub struct Repo<'e> {
    pub env: &'e IsolatedGitEnv,
    pub path: PathBuf,
    pub git_dir: PathBuf,
    pub common_dir: PathBuf,
    pub labels: BTreeMap<String, String>,
    pub sha256: bool,
    pub children: Vec<Repo<'e>>,
}

impl Repo<'_> {
    /// Runs git in the repository (or `o.cwd`); panics on failure unless `o.expect_fail`.
    pub fn git(&self, args: &[&str], o: GitOpts<'_>) -> GitRun {
        let cwd = o.cwd.unwrap_or(&self.path);
        let r = run_git(self.env, cwd, args, o.stdin, &[]);
        assert!(
            o.expect_fail || r.code == 0,
            "git {} failed with exit code {} in {}: {}",
            args.join(" "),
            r.code,
            cwd.display(),
            r.stderr.trim()
        );
        r
    }

    /// The commit a label names.
    pub fn oid(&self, label: &str) -> String {
        self.labels
            .get(label)
            .unwrap_or_else(|| panic!("unknown label {label:?}"))
            .clone()
    }

    pub fn path_str(&self) -> String {
        self.path.to_str().expect("UTF-8 temporary path").to_owned()
    }

    fn resolve_dirs(&mut self) {
        let gd = run_git(
            self.env,
            &self.path,
            &["rev-parse", "--absolute-git-dir"],
            None,
            &[],
        );
        let cd = run_git(
            self.env,
            &self.path,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            None,
            &[],
        );
        assert_eq!(gd.code, 0, "{}", gd.stderr);
        assert_eq!(cd.code, 0, "{}", cd.stderr);
        self.git_dir = PathBuf::from(text(&gd));
        self.common_dir = PathBuf::from(text(&cd));
    }

    fn write_file(&self, rel: &str, content: &[u8]) {
        let abs = safe_join(&self.path, rel);
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).expect("create parent directories");
        }
        fs::write(&abs, content).expect("write a fixture file");
    }

    fn delete_file(&self, rel: &str) {
        let abs = safe_join(&self.path, rel);
        if abs.is_dir() {
            let _ = fs::remove_dir_all(&abs);
        } else {
            let _ = fs::remove_file(&abs);
        }
    }
}

/// Resolves a repository-relative path, refusing anything that escapes the repository.
fn safe_join(root: &Path, rel: &str) -> PathBuf {
    assert!(
        !rel.is_empty() && !rel.starts_with('/') && !rel.split('/').any(|s| s == ".."),
        "path must be repository-relative: {rel:?}"
    );
    rel.split('/').fold(root.to_path_buf(), |p, s| p.join(s))
}

/// The state a step works on.
pub struct Ctx<'e> {
    repo: Repo<'e>,
    parent: PathBuf,
    repo_name: String,
    date: String,
}

impl Ctx<'_> {
    fn run_with(
        &self,
        args: &[&str],
        allow_fail: bool,
        extra: &[(&str, &str)],
        cwd: Option<&Path>,
    ) -> GitRun {
        let mut env = vec![
            ("GIT_AUTHOR_DATE", self.date.as_str()),
            ("GIT_COMMITTER_DATE", self.date.as_str()),
            ("GIT_LITERAL_PATHSPECS", "1"),
        ];
        env.extend_from_slice(extra);
        let cwd = cwd.unwrap_or(&self.repo.path);
        let r = run_git(self.repo.env, cwd, args, None, &env);
        assert!(
            allow_fail || r.code == 0,
            "git {} failed with exit code {} in {}: {}",
            args.join(" "),
            r.code,
            cwd.display(),
            r.stderr.trim()
        );
        r
    }

    fn run(&self, args: &[&str]) -> GitRun {
        self.run_with(args, false, &[], None)
    }

    fn rev(&self, x: &str) -> String {
        self.repo
            .labels
            .get(x)
            .cloned()
            .unwrap_or_else(|| x.to_owned())
    }

    fn label_head(&mut self, label: &str) {
        let head = text(&self.run(&["rev-parse", "HEAD"]));
        self.repo.labels.insert(label.to_owned(), head);
    }
}

type Step<'e> = Box<dyn FnOnce(&mut Ctx<'e>) + 'e>;

static REPO_COUNTER: AtomicUsize = AtomicUsize::new(0);

/// Options of [`Fixture::commit`].
#[derive(Debug, Default, Clone)]
pub struct CommitOpts {
    pub files: Vec<(String, Vec<u8>)>,
    pub remove: Vec<String>,
    pub message: Option<String>,
    pub author: Option<(String, String)>,
}

/// `(path, content)` pairs from string literals.
pub fn files(entries: &[(&str, &str)]) -> Vec<(String, Vec<u8>)> {
    entries
        .iter()
        .map(|(p, c)| ((*p).to_owned(), c.as_bytes().to_vec()))
        .collect()
}

/// Fluent description of a repository; nothing runs until [`Fixture::build`].
pub struct Fixture<'e> {
    env: &'e IsolatedGitEnv,
    name: Option<String>,
    bare: bool,
    sha256: bool,
    steps: Vec<Step<'e>>,
}

impl<'e> Fixture<'e> {
    pub fn new(env: &'e IsolatedGitEnv) -> Self {
        Self {
            env,
            name: None,
            bare: false,
            sha256: false,
            steps: Vec::new(),
        }
    }

    pub fn named(env: &'e IsolatedGitEnv, name: &str) -> Self {
        Self {
            name: Some(name.to_owned()),
            ..Self::new(env)
        }
    }

    fn add(mut self, step: impl FnOnce(&mut Ctx<'e>) + 'e) -> Self {
        self.steps.push(Box::new(step));
        self
    }

    /// A new builder in the same isolated environment (for submodule sources).
    pub fn sibling(&self) -> Self {
        Self::new(self.env)
    }

    pub fn bare(mut self) -> Self {
        self.bare = true;
        self
    }

    pub fn sha256(mut self) -> Self {
        self.sha256 = true;
        self
    }

    /// Writes/removes files, stages exactly those paths and commits; `label` names the commit.
    pub fn commit(self, label: &str, o: CommitOpts) -> Self {
        let label = label.to_owned();
        self.add(move |c| {
            let mut touched = Vec::new();
            for (p, content) in &o.files {
                c.repo.write_file(p, content);
                touched.push(p.clone());
            }
            for p in &o.remove {
                c.repo.delete_file(p);
                touched.push(p.clone());
            }
            if !touched.is_empty() {
                let mut args = vec!["add", "-A", "--"];
                args.extend(touched.iter().map(String::as_str));
                c.run(&args);
            }
            let message = o.message.clone().unwrap_or_else(|| label.clone());
            let extra: Vec<(&str, &str)> = match &o.author {
                Some((name, email)) => vec![
                    ("GIT_AUTHOR_NAME", name.as_str()),
                    ("GIT_AUTHOR_EMAIL", email.as_str()),
                ],
                None => vec![],
            };
            c.run_with(&["commit", "-q", "-m", &message], false, &extra, None);
            c.label_head(&label);
        })
    }

    /// A commit of `files` with the label as message.
    pub fn commit_files(self, label: &str, entries: &[(&str, &str)]) -> Self {
        self.commit(
            label,
            CommitOpts {
                files: files(entries),
                ..CommitOpts::default()
            },
        )
    }

    /// `git branch <name> [<at>]`, optionally checked out.
    pub fn branch(self, name: &str, at: Option<&str>, checkout: bool) -> Self {
        let name = name.to_owned();
        let at = at.map(str::to_owned);
        self.add(move |c| {
            let mut args = vec!["branch".to_owned(), name.clone()];
            if let Some(at) = &at {
                args.push(c.rev(at));
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            c.run(&args);
            if checkout {
                c.run(&["checkout", "-q", &name]);
            }
        })
    }

    /// `git checkout <target>`.
    pub fn checkout(self, target: &str) -> Self {
        let target = target.to_owned();
        self.add(move |c| {
            let rev = c.rev(&target);
            c.run(&["checkout", "-q", &rev]);
        })
    }

    /// Merges several sources at once; `label` names the resulting commit.
    pub fn merge(self, sources: &[&str], label: &str) -> Self {
        let sources: Vec<String> = sources.iter().map(|s| (*s).to_owned()).collect();
        let label = label.to_owned();
        self.add(move |c| {
            let revs: Vec<String> = sources.iter().map(|s| c.rev(s)).collect();
            let message = format!("Merge {}", sources.join(" "));
            let mut args = vec!["merge", "-q", "-m", &message];
            args.extend(revs.iter().map(String::as_str));
            c.run(&args);
            c.label_head(&label);
        })
    }

    /// Lightweight tag, or annotated when `message` is given.
    pub fn tag(self, name: &str, at: Option<&str>, message: Option<&str>) -> Self {
        let name = name.to_owned();
        let at = at.map(str::to_owned);
        let message = message.map(str::to_owned);
        self.add(move |c| {
            let mut args = vec!["tag".to_owned()];
            if let Some(m) = &message {
                args.extend(["-a".to_owned(), "-m".to_owned(), m.clone()]);
            }
            args.push(name.clone());
            if let Some(at) = &at {
                args.push(c.rev(at));
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            c.run(&args);
        })
    }

    /// Writes `files` then `git stash push`; panics when nothing was stashed.
    pub fn stash(self, message: &str, entries: &[(&str, &str)], include_untracked: bool) -> Self {
        let message = message.to_owned();
        let entries = files(entries);
        self.add(move |c| {
            for (p, content) in &entries {
                c.repo.write_file(p, content);
            }
            let mut args = vec!["stash", "push", "-q", "-m", &message];
            if include_untracked {
                args.push("--include-untracked");
            }
            let verify = ["rev-parse", "-q", "--verify", "refs/stash"];
            let before = c.run_with(&verify, true, &[], None);
            // git 2.43 loses untracked files when `stash -u` runs with literal pathspecs.
            c.run_with(&args, false, &[("GIT_LITERAL_PATHSPECS", "0")], None);
            let after = c.run_with(&verify, true, &[], None);
            assert!(
                after.code == 0 && text(&after) != text(&before),
                "stash(): nothing was stashed"
            );
        })
    }

    /// Linked worktree outside the main worktree, on `branch` (default: a new branch `name`).
    pub fn worktree(self, name: &str, branch: Option<&str>, detach: bool) -> Self {
        let name = name.to_owned();
        let branch = branch.map(str::to_owned);
        self.add(move |c| {
            let dir = c.parent.join(format!("{}-worktrees", c.repo_name));
            fs::create_dir_all(&dir).expect("create the worktrees directory");
            let path = dir.join(&name);
            let path = path.to_str().expect("UTF-8 path").to_owned();
            if detach {
                c.run(&["worktree", "add", "-q", "--detach", &path]);
                return;
            }
            let branch = branch.clone().unwrap_or_else(|| name.clone());
            let refname = format!("refs/heads/{branch}");
            let exists = c.run_with(
                &["show-ref", "--verify", "--quiet", &refname],
                true,
                &[],
                None,
            );
            if exists.code == 0 {
                c.run(&["worktree", "add", "-q", &path, &branch]);
            } else {
                c.run(&["worktree", "add", "-q", "-b", &branch, &path]);
            }
        })
    }

    /// Clones `from` as an initialised submodule at `path`.
    pub fn submodule(self, name: &str, from: Fixture<'e>, path: &str) -> Self {
        let name = name.to_owned();
        let path = path.to_owned();
        self.add(move |c| {
            let child = from.build();
            let source = child.path_str();
            c.repo.children.push(child);
            let modules = c.repo.common_dir.join("modules");
            fs::create_dir_all(&modules).expect("create .git/modules");
            let modules_dir = modules.join(&name);
            let modules_dir = modules_dir.to_str().expect("UTF-8 path").to_owned();
            c.run(&[
                "clone",
                "-q",
                "--separate-git-dir",
                &modules_dir,
                &source,
                &path,
            ]);
            c.run(&["add", "--", &path]);
            // The recorded URL is a stable placeholder so the superproject's object ids do not
            // depend on the temporary location.
            let key_path = format!("submodule.{name}.path");
            let key_url = format!("submodule.{name}.url");
            let url = format!("https://example.invalid/{name}.git");
            c.run(&["config", "-f", ".gitmodules", &key_path, &path]);
            c.run(&["config", "-f", ".gitmodules", &key_url, &url]);
            c.run(&["add", "--", ".gitmodules"]);
            c.run(&["config", &key_url, &source]);
            c.run(&["config", &format!("submodule.{name}.active"), "true"]);
            c.run(&["commit", "-q", "-m", &format!("Add submodule {name}")]);
            c.label_head(&format!("submodule:{name}"));
        })
    }

    /// Bare remote on disk with everything pushed and the current branch tracking it.
    pub fn remote(self, name: &str) -> Self {
        let name = name.to_owned();
        self.add(move |c| {
            let path = c.parent.join(format!("{}.remote-{name}.git", c.repo_name));
            let path = path.to_str().expect("UTF-8 path").to_owned();
            let mut init = vec!["init", "-q", "--bare"];
            if c.repo.sha256 {
                init.push("--object-format=sha256");
            }
            init.push(&path);
            c.run(&init);
            c.run(&["remote", "add", &name, &path]);
            let head = c.run_with(&["rev-parse", "--verify", "-q", "HEAD"], true, &[], None);
            if head.code != 0 {
                return;
            }
            c.run(&["push", "-q", &name, "--all"]);
            c.run(&["push", "-q", &name, "--tags"]);
            let branch = c.run_with(&["symbolic-ref", "-q", "--short", "HEAD"], true, &[], None);
            if branch.code == 0 {
                c.run(&["push", "-q", "--set-upstream", &name, &text(&branch)]);
            }
        })
    }

    /// `git config <key> <value>` in the repository.
    pub fn config(self, key: &str, value: &str) -> Self {
        let (key, value) = (key.to_owned(), value.to_owned());
        self.add(move |c| {
            c.run(&["config", &key, &value]);
        })
    }

    /// Leaves a merge in progress with an unmerged `conflict.txt` (labels `conflict-base`,
    /// `conflict-ours`, `conflict-theirs`).
    pub fn conflict(self) -> Self {
        self.add(|c| {
            let path = "conflict.txt";
            let commit = |c: &mut Ctx<'e>, label: &str, content: &str| {
                c.repo.write_file(path, content.as_bytes());
                c.run(&["add", "--", path]);
                c.run(&["commit", "-q", "-m", label]);
                c.label_head(label);
            };
            commit(c, "conflict-base", "line 1\nbase\nline 3\n");
            let original = c.run_with(&["symbolic-ref", "-q", "--short", "HEAD"], true, &[], None);
            let return_to = if original.code == 0 {
                text(&original)
            } else {
                text(&c.run(&["rev-parse", "HEAD"]))
            };
            c.run(&["checkout", "-q", "-b", "conflict-theirs"]);
            commit(c, "conflict-theirs", "line 1\ntheirs\nline 3\n");
            c.run(&["checkout", "-q", &return_to]);
            commit(c, "conflict-ours", "line 1\nours\nline 3\n");
            let r = c.run_with(&["merge", "--no-edit", "conflict-theirs"], true, &[], None);
            assert_eq!(
                r.code, 1,
                "conflict(): expected a merge conflict: {}",
                r.stderr
            );
        })
    }

    /// Detaches HEAD at `at` (default: the current commit).
    pub fn detach(self, at: Option<&str>) -> Self {
        let at = at.map(str::to_owned);
        self.add(move |c| {
            let mut args = vec![
                "checkout".to_owned(),
                "-q".to_owned(),
                "--detach".to_owned(),
            ];
            if let Some(at) = &at {
                args.push(c.rev(at));
            }
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            c.run(&args);
        })
    }

    /// `git checkout --orphan <name>` with an emptied index and worktree.
    pub fn orphan(self, name: &str) -> Self {
        let name = name.to_owned();
        self.add(move |c| {
            c.run(&["checkout", "-q", "--orphan", &name]);
            c.run(&["rm", "-rfq", "--ignore-unmatch", "."]);
            c.run(&["clean", "-fdxq"]);
        })
    }

    /// Writes files into the worktree; does not stage them.
    pub fn files(self, entries: &[(&str, &[u8])]) -> Self {
        let entries: Vec<(String, Vec<u8>)> = entries
            .iter()
            .map(|(p, c)| ((*p).to_owned(), c.to_vec()))
            .collect();
        self.add(move |c| {
            for (p, content) in &entries {
                c.repo.write_file(p, content);
            }
        })
    }

    /// Writes text files into the worktree; does not stage them.
    pub fn text_files(self, entries: &[(&str, &str)]) -> Self {
        let bytes: Vec<(&str, &[u8])> = entries.iter().map(|(p, c)| (*p, c.as_bytes())).collect();
        self.files(&bytes)
    }

    /// Deletes files from the worktree without staging the deletion.
    pub fn delete_files(self, paths: &[&str]) -> Self {
        let paths: Vec<String> = paths.iter().map(|p| (*p).to_owned()).collect();
        self.add(move |c| {
            for p in &paths {
                c.repo.delete_file(p);
            }
        })
    }

    /// Writes `text` with every line ending converted to CRLF.
    pub fn crlf(self, path: &str, content: &str) -> Self {
        let path = path.to_owned();
        let converted = content.replace("\r\n", "\n").replace('\n', "\r\n");
        self.add(move |c| c.repo.write_file(&path, converted.as_bytes()))
    }

    /// Escape hatch: runs `git <args>` with the step's counter date.
    pub fn exec(self, args: &[&str]) -> Self {
        let args: Vec<String> = args.iter().map(|a| (*a).to_owned()).collect();
        self.add(move |c| {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            c.run(&args);
        })
    }

    /// Cuts history below `depth` commits of HEAD.
    pub fn shallow(self, depth: usize) -> Self {
        self.add(move |c| {
            let list = text(&c.run(&["rev-list", &format!("--max-count={depth}"), "HEAD"]));
            let oldest = list.lines().last().expect("a commit").to_owned();
            fs::write(c.repo.common_dir.join("shallow"), format!("{oldest}\n"))
                .expect("write .git/shallow");
        })
    }

    /// Runs every step in order.
    pub fn build(self) -> Repo<'e> {
        let env = self.env;
        let parent = env.root().join("repos");
        fs::create_dir_all(&parent).expect("create the repos directory");
        let repo_name = self.name.clone().unwrap_or_else(|| {
            let n = REPO_COUNTER.fetch_add(1, Ordering::SeqCst) + 1;
            format!("repo-{n}")
        });
        let stage_path = parent.join(if self.bare {
            format!("{repo_name}.work")
        } else {
            repo_name.clone()
        });
        let final_path = parent.join(&repo_name);
        fs::create_dir(&stage_path).expect("repository names must be unique");
        let mut repo = Repo {
            env,
            path: stage_path,
            git_dir: PathBuf::new(),
            common_dir: PathBuf::new(),
            labels: BTreeMap::new(),
            sha256: self.sha256,
            children: Vec::new(),
        };
        let mut init = vec!["init", "-q"];
        if self.sha256 {
            init.push("--object-format=sha256");
        }
        init.push(".");
        let r = run_git(env, &repo.path, &init, None, &[]);
        assert_eq!(r.code, 0, "{}", r.stderr);
        repo.resolve_dirs();
        let mut ctx = Ctx {
            repo,
            parent,
            repo_name,
            date: String::new(),
        };
        let mut next = FIXTURE_EPOCH_SECONDS;
        for step in self.steps {
            ctx.date = format_fixture_date(next);
            next += FIXTURE_DATE_STEP_SECONDS;
            step(&mut ctx);
        }
        let repo = ctx.repo;
        if !self.bare {
            return repo;
        }
        let final_str = final_path.to_str().expect("UTF-8 path").to_owned();
        let r = run_git(
            env,
            &repo.path,
            &["clone", "-q", "--bare", ".", &final_str],
            None,
            &[],
        );
        assert_eq!(r.code, 0, "{}", r.stderr);
        let mut bare = Repo {
            env,
            path: final_path,
            git_dir: PathBuf::new(),
            common_dir: PathBuf::new(),
            labels: repo.labels,
            sha256: repo.sha256,
            children: repo.children,
        };
        bare.resolve_dirs();
        bare
    }
}

/// The scenario catalogue (the subset the parser corpus uses).
pub mod scenarios {
    use super::{CommitOpts, Fixture, files};

    fn history(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files(
            "a",
            &[("README.md", "hello\n"), ("src/index.ts", "export {};\n")],
        )
        .commit_files("b", &[("README.md", "hello world\n")])
        .commit_files("c", &[("docs/guide.md", "# Guide\n")])
    }

    const PNG_LIKE: [u8; 14] = [
        0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0, 0, 0, 13, 0xff, 0xfe,
    ];

    pub fn basic(b: Fixture<'_>) -> Fixture<'_> {
        history(b).branch("feature", Some("b"), false)
    }

    pub fn tracked_branch(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files("a", &[("README.md", "hello\n")])
            .commit_files("b", &[("README.md", "hello world\n")])
            .remote("origin")
            .commit_files("c", &[("local.txt", "only local\n")])
            .branch("feature", Some("b"), false)
    }

    pub fn detached(b: Fixture<'_>) -> Fixture<'_> {
        history(b).detach(Some("b"))
    }

    pub fn bare(b: Fixture<'_>) -> Fixture<'_> {
        history(b.bare()).branch("feature", Some("b"), false).tag(
            "v1.0.0",
            Some("b"),
            Some("release"),
        )
    }

    pub fn shallow(b: Fixture<'_>) -> Fixture<'_> {
        let mut x = b;
        for i in 1..=5 {
            let label = format!("s{i}");
            let content = format!("rev {i}\n");
            x = x.commit_files(&label, &[("f.txt", &content)]);
        }
        x.shallow(2)
    }

    pub fn worktrees(b: Fixture<'_>) -> Fixture<'_> {
        history(b)
            .branch("feature", Some("b"), false)
            .worktree("wt-1", Some("feature"), false)
            .worktree("wt-detached", None, true)
    }

    pub fn submodules(b: Fixture<'_>) -> Fixture<'_> {
        let lib = b
            .sibling()
            .commit_files("lib-a", &[("lib.txt", "library\n")]);
        b.commit_files("a", &[("README.md", "super\n")])
            .submodule("lib", lib, "vendor/lib")
    }

    pub fn sha256(b: Fixture<'_>) -> Fixture<'_> {
        b.sha256()
            .commit_files("a", &[("README.md", "hello\n")])
            .commit_files("b", &[("README.md", "hello world\n")])
    }

    pub fn unicode_paths(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files(
            "a",
            &[
                ("café.txt", "accent\n"),
                ("日本語/ファイル.md", "japanese\n"),
                ("with space/file name.txt", "spaces\n"),
                ("emoji-😀.txt", "emoji\n"),
                ("apostrophe'and#hash.txt", "punctuation\n"),
                ("[glob]{set}.txt", "glob characters\n"),
            ],
        )
        .commit_files("b", &[("café.txt", "accent changed\n")])
    }

    pub fn crlf(b: Fixture<'_>) -> Fixture<'_> {
        b.crlf("windows.txt", "one\ntwo\nthree\n")
            .text_files(&[
                ("unix.txt", "one\ntwo\nthree\n"),
                ("mixed.txt", "one\r\ntwo\nthree\r\n"),
            ])
            .exec(&["add", "--", "windows.txt", "unix.txt", "mixed.txt"])
            .commit("a", CommitOpts::default())
    }

    pub fn conflict(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files("a", &[("README.md", "hello\n")]).conflict()
    }

    pub fn octopus(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files("a", &[("README.md", "hello\n")])
            .branch("b1", None, true)
            .commit_files("b1", &[("one.txt", "1\n")])
            .checkout("main")
            .branch("b2", None, true)
            .commit_files("b2", &[("two.txt", "2\n")])
            .checkout("main")
            .branch("b3", None, true)
            .commit_files("b3", &[("three.txt", "3\n")])
            .checkout("main")
            .commit_files("m", &[("main.txt", "m\n")])
            .merge(&["b1", "b2", "b3"], "octopus")
    }

    pub fn orphan(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files("a", &[("README.md", "hello\n")])
            .orphan("orphan-branch")
            .commit_files("o1", &[("ORPHAN.md", "no parent\n")])
    }

    pub fn dirty_tree(b: Fixture<'_>) -> Fixture<'_> {
        b.commit_files(
            "a",
            &[
                ("tracked.txt", "one\n"),
                ("staged.txt", "one\n"),
                ("deleted.txt", "one\n"),
                ("gone.txt", "one\n"),
            ],
        )
        .text_files(&[
            ("tracked.txt", "one\nunstaged change\n"),
            ("staged.txt", "one\nstaged change\n"),
        ])
        .exec(&["add", "--", "staged.txt"])
        .text_files(&[("added.txt", "new and staged\n")])
        .exec(&["add", "--", "added.txt"])
        .text_files(&[("untracked.txt", "untracked\n")])
        .exec(&["rm", "-q", "--", "gone.txt"])
        .text_files(&[("ignored.log", "ignored\n"), (".gitignore", "*.log\n")])
        .delete_files(&["deleted.txt"])
    }

    pub fn binary(b: Fixture<'_>) -> Fixture<'_> {
        let mut grown = PNG_LIKE.to_vec();
        grown.extend_from_slice(&[0, 1, 2, 3]);
        b.commit(
            "a",
            CommitOpts {
                files: vec![
                    ("image.png".to_owned(), PNG_LIKE.to_vec()),
                    ("text.txt".to_owned(), b"text\n".to_vec()),
                ],
                ..CommitOpts::default()
            },
        )
        .commit(
            "b",
            CommitOpts {
                files: vec![("image.png".to_owned(), grown)],
                ..CommitOpts::default()
            },
        )
    }

    pub fn renames(b: Fixture<'_>) -> Fixture<'_> {
        let old =
            "a fairly long line of text that makes similarity detection reliable\n".repeat(10);
        let one = "first file of a directory that is going to be renamed as a whole\n".repeat(10);
        let two = "second file of a directory that is going to be renamed as a whole\n".repeat(10);
        b.commit(
            "a",
            CommitOpts {
                files: files(&[
                    ("old-name.txt", &old),
                    ("dir/one.txt", &one),
                    ("dir/two.txt", &two),
                ]),
                ..CommitOpts::default()
            },
        )
        .exec(&["mv", "old-name.txt", "new-name.txt"])
        .commit(
            "b",
            CommitOpts {
                message: Some("rename file".into()),
                ..CommitOpts::default()
            },
        )
        .exec(&["mv", "dir", "renamed-dir"])
        .commit(
            "c",
            CommitOpts {
                message: Some("rename directory".into()),
                ..CommitOpts::default()
            },
        )
    }

    pub fn empty(b: Fixture<'_>) -> Fixture<'_> {
        b
    }
}
