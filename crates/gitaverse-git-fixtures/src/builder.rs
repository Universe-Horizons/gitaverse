//! The `RepoFixture` DSL (port of `builder.ts`).
//!
//! A builder is a fluent description of a repository; nothing runs until
//! [`RepoFixtureBuilder::build`]. Every step runs with the next counter date of the repository's
//! own [`DateSequence`] and `GIT_LITERAL_PATHSPECS=1` (file names with glob characters are
//! literal), so two builds of one recipe give identical object ids, in any environment and in
//! TypeScript and Rust alike. Revisions (`at`, `target`, merge sources) are commit labels or
//! anything git accepts; names and revisions must not start with `-`.
//!
//! Arguments TypeScript rejects when a step is added (`RangeError` at call time) are recorded and
//! returned by `build()` before anything touches the disk.

use std::collections::BTreeMap;
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use gitaverse_domain::ObjectFormat;
use gitaverse_kernel::{AppError, Result};

use crate::bytes::{deterministic_bytes, hash_string, to_crlf};
use crate::dates::DateSequence;
use crate::env::FixtureEnv;
use crate::error::{IoContext as _, invalid, precondition};
use crate::fs_utils::{keep_temporary_files, remove_with_retry};
use crate::git_runner::{GitRun, text};
use crate::hooks::{build_hook_script, hook_file_mode, host_platform};
use crate::repo::{Repo, RepoParts, RunOptions, safe_join};

/// Content of a fixture file (text or raw bytes).
pub type FileContent = Vec<u8>;

fn file_list<I, P, C>(files: I) -> Vec<(String, FileContent)>
where
    I: IntoIterator<Item = (P, C)>,
    P: Into<String>,
    C: AsRef<[u8]>,
{
    files
        .into_iter()
        .map(|(p, c)| (p.into(), c.as_ref().to_vec()))
        .collect()
}

/// Author identity for [`CommitOptions::author`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    /// Name.
    pub name: String,
    /// E-mail address.
    pub email: String,
}

/// Options of [`RepoFixtureBuilder::commit`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommitOptions {
    /// Files to write (and stage).
    pub files: Vec<(String, FileContent)>,
    /// Files or directories to delete (and stage).
    pub remove: Vec<String>,
    /// Commit message; default the label.
    pub message: Option<String>,
    /// Author; the committer stays the pinned fixture identity.
    pub author: Option<Person>,
    /// `--allow-empty`.
    pub allow_empty: bool,
    /// `--amend` (the label moves to the amended commit).
    pub amend: bool,
}

impl CommitOptions {
    /// Options writing `files` (path and content).
    pub fn with_files<I, P, C>(files: I) -> Self
    where
        I: IntoIterator<Item = (P, C)>,
        P: Into<String>,
        C: AsRef<[u8]>,
    {
        Self {
            files: file_list(files),
            ..Self::default()
        }
    }

    /// Adds a file to write.
    #[must_use]
    pub fn file(mut self, path: impl Into<String>, content: impl AsRef<[u8]>) -> Self {
        self.files.push((path.into(), content.as_ref().to_vec()));
        self
    }

    /// Adds a path to delete.
    #[must_use]
    pub fn remove(mut self, path: impl Into<String>) -> Self {
        self.remove.push(path.into());
        self
    }

    /// Sets the message.
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Sets the author.
    #[must_use]
    pub fn author(mut self, name: impl Into<String>, email: impl Into<String>) -> Self {
        self.author = Some(Person {
            name: name.into(),
            email: email.into(),
        });
        self
    }

    /// Sets `--allow-empty`.
    #[must_use]
    pub fn allow_empty(mut self) -> Self {
        self.allow_empty = true;
        self
    }

    /// Sets `--amend`.
    #[must_use]
    pub fn amend(mut self) -> Self {
        self.amend = true;
        self
    }
}

/// Options of [`RepoFixtureBuilder::branch`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BranchOptions {
    /// Start point (a label or a revision); default `HEAD`.
    pub at: Option<String>,
    /// Check the branch out after creating it.
    pub checkout: bool,
}

impl BranchOptions {
    /// A branch at `at`.
    pub fn at(at: impl Into<String>) -> Self {
        Self {
            at: Some(at.into()),
            checkout: false,
        }
    }

    /// A branch at `HEAD` that is checked out.
    pub fn checkout() -> Self {
        Self {
            at: None,
            checkout: true,
        }
    }
}

/// Options of [`RepoFixtureBuilder::checkout`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CheckoutOptions {
    /// `--detach`.
    pub detach: bool,
}

/// Options of [`RepoFixtureBuilder::merge`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeOptions {
    /// `--no-ff`.
    pub no_ff: bool,
    /// `--squash`, then a commit `Squashed <sources>`.
    pub squash: bool,
    /// Label of the resulting commit.
    pub label: Option<String>,
}

impl MergeOptions {
    /// Options labelling the resulting commit.
    pub fn label(label: impl Into<String>) -> Self {
        Self {
            label: Some(label.into()),
            ..Self::default()
        }
    }

    /// Sets `--no-ff`.
    #[must_use]
    pub fn no_ff(mut self) -> Self {
        self.no_ff = true;
        self
    }

    /// Sets `--squash`.
    #[must_use]
    pub fn squash(mut self) -> Self {
        self.squash = true;
        self
    }
}

/// Options of [`RepoFixtureBuilder::tag`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TagOptions {
    /// Target (a label or a revision); default `HEAD`.
    pub at: Option<String>,
    /// Annotated tag with this message.
    pub message: Option<String>,
    /// Signed tag (`-s`); needs a configured key, so it fails in the isolated environment.
    pub sign: bool,
}

impl TagOptions {
    /// A tag at `at`.
    pub fn at(at: impl Into<String>) -> Self {
        Self {
            at: Some(at.into()),
            ..Self::default()
        }
    }

    /// An annotated tag at `HEAD`.
    pub fn annotated(message: impl Into<String>) -> Self {
        Self {
            message: Some(message.into()),
            ..Self::default()
        }
    }

    /// Sets the annotation message.
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }
}

/// Options of [`RepoFixtureBuilder::stash`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StashOptions {
    /// Stash message; default `stash`.
    pub message: Option<String>,
    /// Files written before stashing.
    pub files: Vec<(String, FileContent)>,
    /// `--include-untracked`.
    pub include_untracked: bool,
}

impl StashOptions {
    /// Options writing `files` before stashing.
    pub fn with_files<I, P, C>(files: I) -> Self
    where
        I: IntoIterator<Item = (P, C)>,
        P: Into<String>,
        C: AsRef<[u8]>,
    {
        Self {
            files: file_list(files),
            ..Self::default()
        }
    }

    /// Sets the message.
    #[must_use]
    pub fn message(mut self, message: impl Into<String>) -> Self {
        self.message = Some(message.into());
        self
    }

    /// Sets `--include-untracked`.
    #[must_use]
    pub fn include_untracked(mut self) -> Self {
        self.include_untracked = true;
        self
    }
}

/// Options of [`RepoFixtureBuilder::worktree`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorktreeOptions {
    /// Branch to check out (created when missing); default a new branch named like the
    /// worktree.
    pub branch: Option<String>,
    /// A detached worktree instead.
    pub detach: bool,
}

/// Where a submodule comes from.
pub enum SubmoduleSource {
    /// A builder (usually a [`RepoFixtureBuilder::sibling`]), built when the step runs; the built
    /// repository is disposed with the superproject.
    Builder(Box<RepoFixtureBuilder>),
    /// An existing repository path.
    Path(String),
}

impl fmt::Debug for SubmoduleSource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Builder(_) => f.write_str("Builder(..)"),
            Self::Path(p) => f.debug_tuple("Path").field(p).finish(),
        }
    }
}

/// Options of [`RepoFixtureBuilder::submodule`].
#[derive(Debug)]
pub struct SubmoduleOptions {
    /// The repository to clone.
    pub from: SubmoduleSource,
    /// Path in the superproject; default the submodule name.
    pub path: Option<String>,
}

impl SubmoduleOptions {
    /// A submodule built from `builder`.
    pub fn from_builder(builder: RepoFixtureBuilder) -> Self {
        Self {
            from: SubmoduleSource::Builder(Box::new(builder)),
            path: None,
        }
    }

    /// A submodule cloned from an existing repository.
    pub fn from_path(path: impl Into<String>) -> Self {
        Self {
            from: SubmoduleSource::Path(path.into()),
            path: None,
        }
    }

    /// Sets the path in the superproject.
    #[must_use]
    pub fn path(mut self, path: impl Into<String>) -> Self {
        self.path = Some(path.into());
        self
    }
}

/// Options of [`RepoFixtureBuilder::remote`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RemoteOptions {
    /// A plain URL instead of a bare remote on disk.
    pub url: Option<String>,
}

impl RemoteOptions {
    /// A remote with a plain URL (nothing is pushed).
    pub fn url(url: impl Into<String>) -> Self {
        Self {
            url: Some(url.into()),
        }
    }
}

/// What both sides of [`RepoFixtureBuilder::conflict`] write.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictSpec {
    /// File both sides edit. Default `conflict.txt`.
    pub path: Option<String>,
    /// Base content. Default `line 1\nbase\nline 3\n`.
    pub base: Option<String>,
    /// Our content. Default `line 1\nours\nline 3\n`.
    pub ours: Option<String>,
    /// Their content. Default `line 1\ntheirs\nline 3\n`.
    pub theirs: Option<String>,
    /// Name of the branch that holds "theirs". Default `conflict-theirs`.
    pub theirs_branch: Option<String>,
    /// Prefix of the three commit labels `<label>-base`, `-ours`, `-theirs`. Default `conflict`.
    pub label: Option<String>,
}

/// Repository creation options of [`RepoFixtureBuilder::init`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct InitOptions {
    /// Build a bare repository.
    pub bare: Option<bool>,
    /// Object format.
    pub object_format: Option<ObjectFormat>,
}

/// Options of [`RepoFixture::with_options`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RepoFixtureOptions {
    /// Directory name under `<env root>/repos`; default `repo-<n>`. Must be unique.
    pub name: Option<String>,
    /// Build a bare repository.
    pub bare: bool,
    /// Object format; default SHA-1.
    pub object_format: Option<ObjectFormat>,
}

impl RepoFixtureOptions {
    /// Options naming the repository directory.
    pub fn named(name: impl Into<String>) -> Self {
        Self {
            name: Some(name.into()),
            ..Self::default()
        }
    }
}

/// Entry point of the DSL (TypeScript `RepoFixture.in(env, opts)`).
#[derive(Debug, Clone, Copy)]
pub struct RepoFixture;

impl RepoFixture {
    /// A builder in `env` (an [`IsolatedGitEnv`](crate::IsolatedGitEnv) or a
    /// [`FixtureEnv`]).
    pub fn in_env(env: impl Into<FixtureEnv>) -> RepoFixtureBuilder {
        Self::with_options(env, RepoFixtureOptions::default())
    }

    /// A builder in `env` with repository options.
    pub fn with_options(
        env: impl Into<FixtureEnv>,
        options: RepoFixtureOptions,
    ) -> RepoFixtureBuilder {
        RepoFixtureBuilder {
            env: env.into(),
            name: options.name,
            bare: options.bare,
            object_format: options.object_format.unwrap_or(ObjectFormat::Sha1),
            steps: Vec::new(),
            invalid: None,
        }
    }
}

/// The state a step works on.
struct Ctx<'r> {
    repo: &'r mut Repo,
    parent: PathBuf,
    repo_name: String,
    /// Date of the current step; every object created by the step uses it.
    date: String,
}

#[derive(Default)]
struct StepRun<'a> {
    allow_fail: bool,
    extra_env: &'a [(&'a str, &'a str)],
}

impl Ctx<'_> {
    fn run_with(&self, args: &[&str], o: &StepRun<'_>) -> Result<GitRun> {
        let mut env: Vec<(&str, &str)> = vec![
            ("GIT_AUTHOR_DATE", &self.date),
            ("GIT_COMMITTER_DATE", &self.date),
            ("GIT_LITERAL_PATHSPECS", "1"),
        ];
        env.extend_from_slice(o.extra_env);
        self.repo.run(
            args,
            &RunOptions {
                cwd: None,
                stdin: None,
                extra_env: &env,
                allow_fail: o.allow_fail,
            },
        )
    }

    fn run(&self, args: &[&str]) -> Result<GitRun> {
        self.run_with(args, &StepRun::default())
    }

    fn try_run(&self, args: &[&str]) -> Result<GitRun> {
        self.run_with(
            args,
            &StepRun {
                allow_fail: true,
                extra_env: &[],
            },
        )
    }

    fn rev(&self, x: &str) -> Result<String> {
        match self.repo.labels().get(x) {
            Some(oid) => Ok(oid.clone()),
            None => safe_arg("revision", x).map(str::to_owned),
        }
    }

    fn label_head(&mut self, label: &str) -> Result<()> {
        let head = text(&self.run(&["rev-parse", "HEAD"])?);
        self.repo.labels_mut().insert(label.to_owned(), head);
        Ok(())
    }
}

type Step = Box<dyn FnOnce(&mut Ctx<'_>) -> Result<()> + Send>;

static REPO_COUNTER: AtomicU64 = AtomicU64::new(0);

/// `^[^/\\:*?"<>|\0]+$`: a single portable directory name.
fn valid_name(name: &str) -> bool {
    !name.is_empty() && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|', '\0'])
}

/// Names and revisions are placed in argv after git options; a leading `-` would be parsed as
/// an option (git has no `--end-of-options` for `checkout`), so it is refused before spawning.
fn safe_arg<'a>(kind: &str, value: &'a str) -> Result<&'a str> {
    if value.is_empty() || value.starts_with('-') {
        return Err(invalid(format!(
            "invalid {kind} {value:?}: must not be empty or start with -"
        )));
    }
    Ok(value)
}

/// `^[A-Za-z0-9_][A-Za-z0-9._-]*$` and not `..`: the name is also the directory under
/// `.git/modules`.
fn valid_submodule_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let first_ok = bytes
        .next()
        .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_');
    first_ok
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
        && name != ".."
}

/// `^[a-z][a-z-]*$`.
fn valid_hook_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_lowercase())
        && bytes.all(|b| b.is_ascii_lowercase() || b == b'-')
}

/// Fluent description of a repository; nothing runs until [`Self::build`].
pub struct RepoFixtureBuilder {
    env: FixtureEnv,
    name: Option<String>,
    bare: bool,
    object_format: ObjectFormat,
    steps: Vec<Step>,
    /// The first argument rejected while adding a step; returned by `build()`.
    invalid: Option<AppError>,
}

impl fmt::Debug for RepoFixtureBuilder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("RepoFixtureBuilder")
            .field("root", &self.env.root())
            .field("name", &self.name)
            .field("bare", &self.bare)
            .field("object_format", &self.object_format)
            .field("steps", &self.steps.len())
            .field("invalid", &self.invalid)
            .finish()
    }
}

impl RepoFixtureBuilder {
    fn add(mut self, step: impl FnOnce(&mut Ctx<'_>) -> Result<()> + Send + 'static) -> Self {
        self.steps.push(Box::new(step));
        self
    }

    fn check(mut self, r: Result<()>) -> Self {
        if let Err(e) = r
            && self.invalid.is_none()
        {
            self.invalid = Some(e);
        }
        self
    }

    /// The first argument rejected so far (TypeScript throws it when the step is added);
    /// [`Self::build`] returns it before running anything.
    pub fn rejected(&self) -> Option<&AppError> {
        self.invalid.as_ref()
    }

    /// Additive: a new builder in the same environment (for submodule sources).
    #[must_use]
    pub fn sibling(&self, options: RepoFixtureOptions) -> Self {
        RepoFixture::with_options(&self.env, options)
    }

    /// Additive: repository creation options; may be called at any point before `build()`.
    #[must_use]
    pub fn init(mut self, options: InitOptions) -> Self {
        if let Some(bare) = options.bare {
            self.bare = bare;
        }
        if let Some(format) = options.object_format {
            self.object_format = format;
        }
        self
    }

    /// Writes/removes files, stages exactly those paths and commits; `label` names the commit.
    #[must_use]
    pub fn commit(self, label: impl Into<String>, o: CommitOptions) -> Self {
        let label = label.into();
        let this = self.check(if label.is_empty() {
            Err(invalid("label must not be empty"))
        } else {
            Ok(())
        });
        this.add(move |c| {
            if !o.amend && c.repo.labels().contains_key(&label) {
                return Err(invalid(format!("duplicate label {label}")));
            }
            let mut touched: Vec<&str> = Vec::new();
            for (p, content) in &o.files {
                c.repo.write_file(p, content)?;
                touched.push(p);
            }
            for p in &o.remove {
                c.repo.delete_file(p)?;
                touched.push(p);
            }
            if !touched.is_empty() {
                let mut args = vec!["add", "-A", "--"];
                args.extend(&touched);
                c.run(&args)?;
            }
            let message = o.message.as_deref().unwrap_or(&label);
            let mut args = vec!["commit", "-q", "-m", message];
            if o.allow_empty {
                args.push("--allow-empty");
            }
            if o.amend {
                args.push("--amend");
            }
            match &o.author {
                None => c.run(&args)?,
                Some(a) => c.run_with(
                    &args,
                    &StepRun {
                        allow_fail: false,
                        extra_env: &[("GIT_AUTHOR_NAME", &a.name), ("GIT_AUTHOR_EMAIL", &a.email)],
                    },
                )?,
            };
            c.label_head(&label)
        })
    }

    /// `git branch <name> [<at>]`, optionally checked out.
    #[must_use]
    pub fn branch(self, name: impl Into<String>, o: BranchOptions) -> Self {
        let name = name.into();
        let this = self.check(safe_arg("branch name", &name).map(drop));
        this.add(move |c| {
            let mut args = vec!["branch".to_owned(), name.clone()];
            if let Some(at) = &o.at {
                args.push(c.rev(at)?);
            }
            c.run(&args.iter().map(String::as_str).collect::<Vec<_>>())?;
            if o.checkout {
                c.run(&["checkout", "-q", &name])?;
            }
            Ok(())
        })
    }

    /// `git checkout <target>`; a label target detaches `HEAD`.
    #[must_use]
    pub fn checkout(self, target: impl Into<String>, o: CheckoutOptions) -> Self {
        let target = target.into();
        self.add(move |c| {
            let rev = c.rev(&target)?;
            let mut args = vec!["checkout", "-q"];
            if o.detach {
                args.push("--detach");
            }
            args.push(&rev);
            c.run(&args).map(drop)
        })
    }

    /// Merges one source (or several at once: octopus); `o.label` names the resulting commit.
    #[must_use]
    pub fn merge<I, S>(self, sources: I, o: MergeOptions) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let sources: Vec<String> = sources.into_iter().map(Into::into).collect();
        self.add(move |c| {
            let revs = sources
                .iter()
                .map(|s| c.rev(s))
                .collect::<Result<Vec<_>>>()?;
            let revs: Vec<&str> = revs.iter().map(String::as_str).collect();
            let joined = sources.join(" ");
            if o.squash {
                let mut args = vec!["merge", "--squash"];
                args.extend(&revs);
                c.run(&args)?;
                let message = format!("Squashed {joined}");
                c.run(&["commit", "-q", "-m", &message, "--allow-empty"])?;
            } else {
                let message = format!("Merge {joined}");
                let mut args = vec!["merge", "-q", "-m", &message];
                if o.no_ff {
                    args.push("--no-ff");
                }
                args.extend(&revs);
                c.run(&args)?;
            }
            match &o.label {
                Some(label) => c.label_head(label),
                None => Ok(()),
            }
        })
    }

    /// Lightweight tag, or annotated when `o.message` is given; `o.sign` needs a configured key.
    #[must_use]
    pub fn tag(self, name: impl Into<String>, o: TagOptions) -> Self {
        let name = name.into();
        let this = self.check(safe_arg("tag name", &name).map(drop));
        this.add(move |c| {
            let mut args: Vec<String> = vec!["tag".into()];
            if o.sign {
                args.extend(["-s".into(), "-m".into()]);
                args.push(o.message.clone().unwrap_or_else(|| name.clone()));
            } else if let Some(message) = &o.message {
                args.extend(["-a".into(), "-m".into(), message.clone()]);
            }
            args.push(name.clone());
            if let Some(at) = &o.at {
                args.push(c.rev(at)?);
            }
            c.run(&args.iter().map(String::as_str).collect::<Vec<_>>())
                .map(drop)
        })
    }

    /// Writes `o.files`, then `git stash push`; fails when nothing was stashed.
    #[must_use]
    pub fn stash(self, o: StashOptions) -> Self {
        self.add(move |c| {
            for (p, content) in &o.files {
                c.repo.write_file(p, content)?;
            }
            let message = o.message.as_deref().unwrap_or("stash");
            let mut args = vec!["stash", "push", "-q", "-m", message];
            if o.include_untracked {
                args.push("--include-untracked");
            }
            let verify = ["rev-parse", "-q", "--verify", "refs/stash"];
            let before = c.try_run(&verify)?;
            // git 2.43 loses untracked files when `stash -u` runs with literal pathspecs.
            c.run_with(
                &args,
                &StepRun {
                    allow_fail: false,
                    extra_env: &[("GIT_LITERAL_PATHSPECS", "0")],
                },
            )?;
            let after = c.try_run(&verify)?;
            // `git stash push` exits 0 with "No local changes to save"; a fixture step must not.
            if after.code != 0 || text(&after) == text(&before) {
                return Err(precondition(
                    "stash(): nothing was stashed (no local changes; untracked files need includeUntracked)",
                ));
            }
            Ok(())
        })
    }

    /// Linked worktree outside the main worktree (in `<repo>-worktrees/<name>`), on `o.branch`
    /// (default: a new branch `name`).
    #[must_use]
    pub fn worktree(self, name: impl Into<String>, o: WorktreeOptions) -> Self {
        let name = name.into();
        let name_ok = valid_name(&name) && !name.starts_with('-') && name != "." && name != "..";
        let mut this = self.check(if name_ok {
            Ok(())
        } else {
            Err(invalid(format!("invalid worktree name {name:?}")))
        });
        if let Some(branch) = &o.branch {
            this = this.check(safe_arg("branch name", branch).map(drop));
        }
        this.add(move |c| {
            let dir = c.parent.join(format!("{}-worktrees", c.repo_name));
            if !c.repo.owned_dirs_mut().contains(&dir) {
                c.repo.owned_dirs_mut().push(dir.clone());
            }
            std::fs::create_dir_all(&dir).ctx("create directory", &dir)?;
            let path = dir.join(&name);
            let path = path.to_string_lossy();
            if o.detach {
                return c
                    .run(&["worktree", "add", "-q", "--detach", &path])
                    .map(drop);
            }
            let branch = o.branch.as_deref().unwrap_or(&name);
            let full = format!("refs/heads/{branch}");
            let exists = c.try_run(&["show-ref", "--verify", "--quiet", &full])?;
            if exists.code == 0 {
                c.run(&["worktree", "add", "-q", &path, branch])?;
            } else {
                c.run(&["worktree", "add", "-q", "-b", branch, &path])?;
            }
            Ok(())
        })
    }

    /// Clones `o.from` (a sibling builder or a repository path) as an initialised submodule. The
    /// recorded URL is a stable placeholder, so the superproject's ids do not depend on the
    /// temporary location; the real location is in the local config. Labels the commit
    /// `submodule:<name>`.
    #[must_use]
    pub fn submodule(self, name: impl Into<String>, o: SubmoduleOptions) -> Self {
        let name = name.into();
        self.add(move |c| {
            if !valid_submodule_name(&name) {
                return Err(invalid(format!("invalid submodule name {name:?}")));
            }
            let source = match o.from {
                SubmoduleSource::Path(p) => safe_arg("submodule source", &p)?.to_owned(),
                SubmoduleSource::Builder(b) => {
                    let child = b.build()?;
                    let source = child.path().to_string_lossy().into_owned();
                    c.repo.children_mut().push(child);
                    source
                }
            };
            let path = o.path.unwrap_or_else(|| name.clone());
            safe_join(c.repo.path(), &path)?;
            let modules = c.repo.common_dir().join("modules");
            std::fs::create_dir_all(&modules).ctx("create directory", &modules)?;
            let modules_dir = modules.join(&name);
            let modules_dir = modules_dir.to_string_lossy();
            c.run(&[
                "clone",
                "-q",
                "--separate-git-dir",
                &modules_dir,
                &source,
                &path,
            ])?;
            c.run(&["add", "--", &path])?;
            let key_path = format!("submodule.{name}.path");
            let key_url = format!("submodule.{name}.url");
            let placeholder = format!("https://example.invalid/{name}.git");
            c.run(&["config", "-f", ".gitmodules", &key_path, &path])?;
            c.run(&["config", "-f", ".gitmodules", &key_url, &placeholder])?;
            c.run(&["add", "--", ".gitmodules"])?;
            c.run(&["config", &key_url, &source])?;
            c.run(&["config", &format!("submodule.{name}.active"), "true"])?;
            c.run(&["commit", "-q", "-m", &format!("Add submodule {name}")])?;
            c.label_head(&format!("submodule:{name}"))
        })
    }

    /// A bare remote on disk (`<repo>.remote-<name>.git`) with every branch and tag pushed and
    /// the current branch tracking it; or, with `o.url`, a remote with a plain URL.
    #[must_use]
    pub fn remote(self, name: impl Into<String>, o: RemoteOptions) -> Self {
        let name = name.into();
        let mut this = self.check(safe_arg("remote name", &name).map(drop));
        if let Some(url) = &o.url {
            this = this.check(safe_arg("remote url", url).map(drop));
        }
        this.add(move |c| {
            if let Some(url) = &o.url {
                return c.run(&["remote", "add", &name, url]).map(drop);
            }
            let path = c.parent.join(format!("{}.remote-{name}.git", c.repo_name));
            c.repo.owned_dirs_mut().push(path.clone());
            let path_str = path.to_string_lossy().into_owned();
            let mut init = vec!["init", "-q", "--bare"];
            if c.repo.object_format() == ObjectFormat::Sha256 {
                init.push("--object-format=sha256");
            }
            init.push(&path_str);
            c.run(&init)?;
            c.run(&["remote", "add", &name, &path_str])?;
            c.repo.remotes_mut().insert(name.clone(), path);
            let head = c.try_run(&["rev-parse", "--verify", "-q", "HEAD"])?;
            if head.code != 0 {
                return Ok(());
            }
            c.run(&["push", "-q", &name, "--all"])?;
            c.run(&["push", "-q", &name, "--tags"])?;
            let branch = c.try_run(&["symbolic-ref", "-q", "--short", "HEAD"])?;
            if branch.code == 0 {
                c.run(&["push", "-q", "--set-upstream", &name, &text(&branch)])?;
            }
            Ok(())
        })
    }

    /// `git config <key> <value>` in the repository.
    #[must_use]
    pub fn config(self, key: impl Into<String>, value: impl Into<String>) -> Self {
        let (key, value) = (key.into(), value.into());
        let this = self.check(safe_arg("config key", &key).map(drop));
        this.add(move |c| c.run(&["config", &key, &value]).map(drop))
    }

    /// Writes an executable `sh` hook (LF-only) that ends with `exit <exit>`.
    #[must_use]
    pub fn hook(self, name: impl Into<String>, script: impl Into<String>, exit: i32) -> Self {
        let (name, script) = (name.into(), script.into());
        self.add(move |c| {
            if !valid_hook_name(&name) {
                return Err(invalid(format!("invalid hook name {name}")));
            }
            let dir = c.repo.common_dir().join("hooks");
            std::fs::create_dir_all(&dir).ctx("create directory", &dir)?;
            let file = dir.join(&name);
            std::fs::write(&file, build_hook_script(&script, exit)?).ctx("write", &file)?;
            set_mode(&file, hook_file_mode(host_platform()))
        })
    }

    /// Creates `index.lock`.
    #[must_use]
    pub fn lock(self) -> Self {
        self.add(|c| {
            let lock = c.repo.git_dir().join("index.lock");
            std::fs::write(&lock, b"").ctx("write", &lock)
        })
    }

    /// Removes `index.lock` (idempotent).
    #[must_use]
    pub fn unlock(self) -> Self {
        self.add(|c| {
            let lock = c.repo.git_dir().join("index.lock");
            crate::fs_utils::remove_tree(&lock).ctx("remove", &lock)
        })
    }

    /// Leaves a merge in progress with an unmerged file (labels `<label>-base`, `-ours`,
    /// `-theirs`).
    #[must_use]
    pub fn conflict(self, spec: ConflictSpec) -> Self {
        self.add(move |c| {
            let path = spec.path.as_deref().unwrap_or("conflict.txt");
            let prefix = spec.label.as_deref().unwrap_or("conflict");
            let theirs_branch = safe_arg(
                "branch name",
                spec.theirs_branch.as_deref().unwrap_or("conflict-theirs"),
            )?;
            let base = spec.base.as_deref().unwrap_or("line 1\nbase\nline 3\n");
            let ours = spec.ours.as_deref().unwrap_or("line 1\nours\nline 3\n");
            let theirs = spec.theirs.as_deref().unwrap_or("line 1\ntheirs\nline 3\n");
            let commit = |c: &mut Ctx<'_>, label: String, content: &str| -> Result<()> {
                c.repo.write_file(path, content)?;
                c.run(&["add", "--", path])?;
                c.run(&["commit", "-q", "-m", &label])?;
                c.label_head(&label)
            };
            commit(c, format!("{prefix}-base"), base)?;
            let original = c.try_run(&["symbolic-ref", "-q", "--short", "HEAD"])?;
            let return_to = if original.code == 0 {
                text(&original)
            } else {
                text(&c.run(&["rev-parse", "HEAD"])?)
            };
            c.run(&["checkout", "-q", "-b", theirs_branch])?;
            commit(c, format!("{prefix}-theirs"), theirs)?;
            c.run(&["checkout", "-q", &return_to])?;
            commit(c, format!("{prefix}-ours"), ours)?;
            let r = c.try_run(&["merge", "--no-edit", theirs_branch])?;
            if r.code != 1 {
                return Err(precondition(format!(
                    "conflict(): expected a merge conflict, git exited {}: {}",
                    r.code, r.stderr
                )));
            }
            Ok(())
        })
    }

    /// Detaches `HEAD` at the current commit.
    #[must_use]
    pub fn detach(self) -> Self {
        self.add(|c| c.run(&["checkout", "-q", "--detach"]).map(drop))
    }

    /// Detaches `HEAD` at `at` (a label or a revision).
    #[must_use]
    pub fn detach_at(self, at: impl Into<String>) -> Self {
        let at = at.into();
        self.add(move |c| {
            let rev = c.rev(&at)?;
            c.run(&["checkout", "-q", "--detach", &rev]).map(drop)
        })
    }

    /// `git checkout --orphan <name>` with an emptied index and worktree.
    #[must_use]
    pub fn orphan(self, name: impl Into<String>) -> Self {
        let name = name.into();
        let this = self.check(safe_arg("branch name", &name).map(drop));
        this.add(move |c| {
            c.run(&["checkout", "-q", "--orphan", &name])?;
            c.run(&["rm", "-rfq", "--ignore-unmatch", "."])?;
            c.run(&["clean", "-fdxq"]).map(drop)
        })
    }

    /// Writes files into the worktree; does not stage them.
    #[must_use]
    pub fn files<I, P, C>(self, files: I) -> Self
    where
        I: IntoIterator<Item = (P, C)>,
        P: Into<String>,
        C: AsRef<[u8]>,
    {
        let files = file_list(files);
        self.add(move |c| {
            for (p, content) in &files {
                c.repo.write_file(p, content)?;
            }
            Ok(())
        })
    }

    /// Additive: deletes files from the worktree without staging the deletion.
    #[must_use]
    pub fn delete_files<I, P>(self, paths: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: Into<String>,
    {
        let paths: Vec<String> = paths.into_iter().map(Into::into).collect();
        self.add(move |c| {
            for p in &paths {
                c.repo.delete_file(p)?;
            }
            Ok(())
        })
    }

    /// Writes raw bytes into the worktree; does not stage them.
    #[must_use]
    pub fn binary(self, path: impl Into<String>, bytes: impl AsRef<[u8]>) -> Self {
        let (path, bytes) = (path.into(), bytes.as_ref().to_vec());
        self.add(move |c| c.repo.write_file(&path, &bytes))
    }

    /// Writes `text` with every line ending converted to CRLF.
    #[must_use]
    pub fn crlf(self, path: impl Into<String>, text: &str) -> Self {
        let (path, content) = (path.into(), to_crlf(text));
        self.add(move |c| c.repo.write_file(&path, &content))
    }

    /// Writes `size` deterministic pseudo-random bytes (seeded by the path).
    #[must_use]
    pub fn large_file(self, path: impl Into<String>, size: usize) -> Self {
        let path = path.into();
        self.add(move |c| {
            let bytes = deterministic_bytes(size, hash_string(&path));
            c.repo.write_file(&path, &bytes)
        })
    }

    /// Escape hatch: runs `git <args>` with the step's counter date; prefer a named step.
    #[must_use]
    pub fn exec<I, S>(self, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let args: Vec<String> = args.into_iter().map(Into::into).collect();
        self.add(move |c| {
            c.run(&args.iter().map(String::as_str).collect::<Vec<_>>())
                .map(drop)
        })
    }

    /// Additive: turns the repository shallow by cutting history below `depth` commits of
    /// `HEAD` (writes `.git/shallow`; no network needed).
    #[must_use]
    pub fn shallow(self, depth: u32) -> Self {
        self.add(move |c| {
            if depth < 1 {
                return Err(invalid("depth must be >= 1"));
            }
            let list = text(&c.run(&["rev-list", &format!("--max-count={depth}"), "HEAD"])?);
            let oldest = list.split('\n').next_back().unwrap_or_default();
            if oldest.is_empty() {
                return Err(precondition("shallow(): repository has no commits"));
            }
            let file = c.repo.common_dir().join("shallow");
            std::fs::write(&file, format!("{oldest}\n")).ctx("write", &file)
        })
    }

    /// Runs every step in order. On failure nothing is left on disk and the error is returned.
    ///
    /// # Errors
    ///
    /// - [`ErrorCode::InvalidArgument`](gitaverse_kernel::ErrorCode::InvalidArgument): an
    ///   argument rejected when its step was added, an invalid or duplicate label, an invalid
    ///   repository, worktree, submodule or hook name, a path escaping the repository.
    /// - [`ErrorCode::GitFailed`](gitaverse_kernel::ErrorCode::GitFailed): a git command failed.
    /// - [`ErrorCode::PreconditionFailed`](gitaverse_kernel::ErrorCode::PreconditionFailed): a
    ///   stash with nothing to stash, a conflict that did not conflict, a shallow cut of an
    ///   empty history.
    /// - [`ErrorCode::Io`](gitaverse_kernel::ErrorCode::Io): the repository name is in use, or a
    ///   file operation failed.
    pub fn build(self) -> Result<Repo> {
        if let Some(e) = self.invalid {
            return Err(e);
        }
        let env = self.env;
        let parent = env.repos_dir();
        std::fs::create_dir_all(&parent).ctx("create directory", &parent)?;
        let n = REPO_COUNTER.fetch_add(1, Ordering::SeqCst) + 1;
        let repo_name = self.name.unwrap_or_else(|| format!("repo-{n}"));
        if !valid_name(&repo_name) || repo_name == "." || repo_name == ".." {
            return Err(invalid(format!("invalid repository name {repo_name:?}")));
        }
        let (bare, object_format) = (self.bare, self.object_format);
        // Bare repositories are staged in a work repository and cloned bare at the end, so that
        // the whole step vocabulary (commit, merge, ...) is available for them.
        let stage_path = parent.join(if bare {
            format!("{repo_name}.work")
        } else {
            repo_name.clone()
        });
        let final_path = parent.join(&repo_name);
        // Fails when the name is already in use: names must be unique.
        std::fs::create_dir(&stage_path).ctx("create directory", &stage_path)?;
        let mut repo = Repo::from_parts(RepoParts {
            env: env.clone(),
            path: stage_path.clone(),
            bare: false,
            object_format,
            labels: BTreeMap::new(),
            dates: DateSequence::new(),
            owned_dirs: Vec::new(),
            children: Vec::new(),
            remotes: BTreeMap::new(),
        });
        let built = run_steps(&mut repo, self.steps, &parent, &repo_name);
        let result = built.and_then(|()| {
            if !bare {
                return Ok(None);
            }
            let dest = final_path.to_string_lossy().into_owned();
            repo.run(
                &["clone", "-q", "--bare", ".", &dest],
                &RunOptions::default(),
            )?;
            Ok(Some(()))
        });
        match result {
            Ok(None) => Ok(repo),
            Ok(Some(())) => {
                let (mut parts, cleanups) = repo.into_parts();
                parts.owned_dirs.insert(0, stage_path);
                parts.path = final_path;
                parts.bare = true;
                let mut bare_repo = Repo::from_parts(parts);
                for cleanup in cleanups {
                    bare_repo.on_dispose(cleanup);
                }
                bare_repo.resolve_dirs()?;
                Ok(bare_repo)
            }
            Err(e) => {
                let _ = repo.dispose();
                if bare && !keep_temporary_files() {
                    let _ = remove_with_retry(&final_path);
                }
                Err(e)
            }
        }
    }
}

fn run_steps(
    repo: &mut Repo,
    steps: Vec<Step>,
    parent: &std::path::Path,
    repo_name: &str,
) -> Result<()> {
    let mut init = vec!["init", "-q"];
    if repo.object_format() == ObjectFormat::Sha256 {
        init.push("--object-format=sha256");
    }
    init.push(".");
    repo.run(&init, &RunOptions::default())?;
    repo.resolve_dirs()?;
    let mut ctx = Ctx {
        repo,
        parent: parent.to_path_buf(),
        repo_name: repo_name.to_owned(),
        date: String::new(),
    };
    for step in steps {
        ctx.date = ctx.repo.next_date();
        step(&mut ctx)?;
    }
    Ok(())
}

#[cfg(unix)]
fn set_mode(file: &std::path::Path, mode: u32) -> Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(mode)).ctx("chmod", file)
}

#[cfg(not(unix))]
#[expect(
    clippy::unnecessary_wraps,
    reason = "same signature as the Unix version; Windows has no mode bits to set"
)]
fn set_mode(_file: &std::path::Path, _mode: u32) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use gitaverse_kernel::ErrorCode;

    fn env() -> FixtureEnv {
        FixtureEnv::new("/nowhere", "/nowhere/home", "git", BTreeMap::new())
    }

    fn rejected(b: &RepoFixtureBuilder) -> String {
        let e = b.rejected().expect("rejected");
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        e.to_string()
    }

    #[test]
    fn names_and_revisions_that_would_be_parsed_as_options_are_rejected_when_added() {
        let b = || RepoFixture::in_env(env()).commit("a", CommitOptions::default());
        assert!(b().rejected().is_none());
        assert!(
            rejected(&b().branch("--delete", BranchOptions::default())).contains("branch name")
        );
        assert!(rejected(&b().tag("-f", TagOptions::default())).contains("tag name"));
        assert!(rejected(&b().orphan("-x")).contains("branch name"));
        assert!(rejected(&b().remote("-v", RemoteOptions::default())).contains("remote name"));
        assert!(
            rejected(&b().remote("o", RemoteOptions::url("--upload-pack=evil")))
                .contains("remote url")
        );
        assert!(rejected(&b().config("--global", "x")).contains("config key"));
        assert!(
            rejected(&b().worktree("-w", WorktreeOptions::default())).contains("worktree name")
        );
        let branch = WorktreeOptions {
            branch: Some("-b".into()),
            detach: false,
        };
        assert!(rejected(&b().worktree("w", branch)).contains("branch name"));
        assert!(
            rejected(&b().worktree("..", WorktreeOptions::default())).contains("worktree name")
        );
        assert!(
            rejected(&b().worktree("a/b", WorktreeOptions::default())).contains("worktree name")
        );
        assert!(
            rejected(&RepoFixture::in_env(env()).commit("", CommitOptions::default()))
                .contains("label")
        );
        // The first rejection wins and build() returns it without touching the disk.
        let e = b()
            .branch("-x", BranchOptions::default())
            .tag("-y", TagOptions::default())
            .build()
            .unwrap_err();
        assert!(e.to_string().contains("branch name"));
    }

    #[test]
    fn name_validators_follow_the_typescript_patterns() {
        assert!(valid_name("my répo with spaces"));
        for bad in [
            "", "a/b", "a\\b", "c:", "x*", "q?", "\"", "<", ">", "|", "nul\0",
        ] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        for ok in ["lib", "_x", "a.b-c_d", "9"] {
            assert!(valid_submodule_name(ok), "{ok}");
        }
        for bad in ["bad name", "..", "-dash", ".hidden", ""] {
            assert!(!valid_submodule_name(bad), "{bad}");
        }
        assert!(valid_hook_name("pre-commit"));
        for bad in ["../evil", "Pre", "-x", "", "a1"] {
            assert!(!valid_hook_name(bad), "{bad}");
        }
    }

    #[test]
    fn option_constructors_set_what_they_name() {
        let c = CommitOptions::with_files([("a", "1")])
            .file("b", b"\x00")
            .remove("c")
            .message("m")
            .author("Bob", "bob@example.com")
            .allow_empty()
            .amend();
        assert_eq!(
            c.files,
            [("a".to_owned(), b"1".to_vec()), ("b".to_owned(), vec![0])]
        );
        assert_eq!(c.remove, ["c"]);
        assert!(c.allow_empty && c.amend);
        assert_eq!(c.author.as_ref().map(|p| p.name.as_str()), Some("Bob"));
        assert_eq!(BranchOptions::at("x").at.as_deref(), Some("x"));
        assert!(BranchOptions::checkout().checkout);
        let m = MergeOptions::label("l").no_ff().squash();
        assert!(m.no_ff && m.squash && m.label.as_deref() == Some("l"));
        assert_eq!(
            TagOptions::at("a").message("m").message.as_deref(),
            Some("m")
        );
        assert_eq!(TagOptions::annotated("r").message.as_deref(), Some("r"));
        let s = StashOptions::with_files([("f", "x")])
            .message("wip")
            .include_untracked();
        assert!(s.include_untracked && s.message.as_deref() == Some("wip"));
        let sub = SubmoduleOptions::from_path("/x").path("vendor/x");
        assert_eq!(sub.path.as_deref(), Some("vendor/x"));
        assert!(format!("{sub:?}").contains("/x"));
        let sub = SubmoduleOptions::from_builder(RepoFixture::in_env(env()));
        assert!(format!("{sub:?}").contains("Builder"));
        assert_eq!(RepoFixtureOptions::named("n").name.as_deref(), Some("n"));
        let b = RepoFixture::in_env(env()).init(InitOptions {
            bare: Some(true),
            object_format: Some(ObjectFormat::Sha256),
        });
        assert!(b.bare && b.object_format == ObjectFormat::Sha256);
        assert!(format!("{b:?}").contains("Sha256"));
        let sibling = b.sibling(RepoFixtureOptions::default());
        assert!(!sibling.bare && sibling.env == b.env);
    }
}
