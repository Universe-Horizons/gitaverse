//! A folder full of repositories, for the scan of repositories in a folder (F-195, Rust
//! addition): [`workspace_folder`] builds, below a directory the caller owns, repositories of
//! every kind the scan tells apart (plain, linked worktree, bare, through a link), in places it
//! must find, skip or stop at.
//!
//! The repositories are built with [`run_git_ok`] directly, not with the [`RepoFixture`]
//! builder: the builder always works under `<env root>/repos/<name>`, a name may not contain
//! `/`, and a built repository deletes its folder when it is dropped. Every commit gets the
//! next date of one [`DateSequence`] for the whole folder, so commit ids and dates are the same
//! on every run.
//!
//! [`RepoFixture`]: crate::RepoFixture

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gitaverse_kernel::Result;

use crate::dates::DateSequence;
use crate::env::FixtureEnv;
use crate::error::{IoContext, invalid};
use crate::git_runner::{GitRun, GitRunOptions, run_git_ok};

/// The paths of a folder built by [`workspace_folder`].
///
/// What a scan of `root` finds with the default options (5 levels, hidden folders skipped):
/// `archive/site.git` (bare), `shop/api`, `shop/api-hotfix` (a linked worktree of `shop/api`),
/// `shop/web`, `tools/scripts` and, on Unix, `tool-link` (the repository `.linked/tool`, through
/// the link). Never found: `node_modules/pkg` (a skipped folder), `deep/a/b/c/d/e/far` (7
/// levels down: the scan is depth limited), `notes` (no repository). With hidden folders
/// searched, `.remotes/web.git` (bare) and `.linked/tool` appear, and the link's row gives way
/// to the real folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceFolder {
    /// The folder everything is built in (as the caller gave it).
    pub root: PathBuf,
    /// `shop/api`: branch `main`, two commits, three uncommitted changes (a modified file, a
    /// staged new file and an untracked file).
    pub shop_api: PathBuf,
    /// `shop/web`: branch `feat/cart`, clean, two commits ahead of its upstream
    /// `origin/feat/cart`.
    pub shop_web: PathBuf,
    /// `.remotes/web.git`: the bare upstream of `shop/web` (hidden, beside `shop/`).
    pub web_remote: PathBuf,
    /// `tools/scripts`: a detached HEAD (one commit behind `main`) with one modified file.
    pub tools_scripts: PathBuf,
    /// `shop/api-hotfix`: a linked worktree of `shop/api` on branch `hotfix/1.2`.
    pub api_hotfix: PathBuf,
    /// `archive/site.git`: a bare repository holding `main` of `shop/api`.
    pub archive_site: PathBuf,
    /// `deep/a/b/c/d/e/far`: a repository 7 levels below the root.
    pub deep_far: PathBuf,
    /// `notes`: a plain folder with two files.
    pub notes: PathBuf,
    /// `node_modules/pkg`: a repository the scan must never list.
    pub node_modules_pkg: PathBuf,
    /// `.linked/tool`: a repository in a hidden folder.
    pub linked_tool: PathBuf,
    /// `tool-link`: a symbolic link to `.linked/tool` (Unix only; `None` elsewhere).
    pub tool_link: Option<PathBuf>,
}

/// Runs git in the folder's environment; commits get the next date of the folder's sequence.
struct Builder {
    env: FixtureEnv,
    dates: DateSequence,
}

impl Builder {
    fn git(&self, cwd: &Path, args: &[&str]) -> Result<GitRun> {
        let options = GitRunOptions {
            cwd: Some(cwd),
            ..GitRunOptions::new(self.env.env())
        };
        run_git_ok(self.env.git(), args, &options)
    }

    /// `git <args>` with the next date as author and committer date.
    fn git_dated(&mut self, cwd: &Path, args: &[&str]) -> Result<GitRun> {
        let date = self.dates.next();
        let mut env: BTreeMap<String, String> = self.env.env().clone();
        env.insert("GIT_AUTHOR_DATE".to_owned(), date.clone());
        env.insert("GIT_COMMITTER_DATE".to_owned(), date);
        let options = GitRunOptions {
            cwd: Some(cwd),
            ..GitRunOptions::new(&env)
        };
        run_git_ok(self.env.git(), args, &options)
    }

    /// An empty repository at `dir` whose HEAD names `branch`.
    fn init(&self, dir: &Path, branch: &str) -> Result<()> {
        std::fs::create_dir_all(dir).ctx("create directory", dir)?;
        self.git(dir, &["init", "-q"])?;
        self.git(
            dir,
            &["symbolic-ref", "HEAD", &format!("refs/heads/{branch}")],
        )?;
        Ok(())
    }

    /// Writes `files` into `dir` and commits everything.
    fn commit(&mut self, dir: &Path, files: &[(&str, &str)], message: &str) -> Result<()> {
        for (name, text) in files {
            write(&dir.join(name), text)?;
        }
        self.git(dir, &["add", "-A"])?;
        self.git_dated(dir, &["commit", "-q", "-m", message])?;
        Ok(())
    }
}

fn write(path: &Path, text: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).ctx("create directory", parent)?;
    }
    std::fs::write(path, text).ctx("write", path)
}

fn text_of(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Builds the folder of repositories described on [`WorkspaceFolder`] below `root`, which must
/// be absent or empty (it is created). Identities come from the environment's pinned global
/// config; every commit is dated from one [`DateSequence`], so commit ids are the same on every
/// run. Nothing is deleted when the result is dropped: `root` belongs to the caller.
///
/// # Errors
///
/// `InvalidArgument` when `root` exists and is not an empty directory; `Io` when a file or
/// folder cannot be written; `GitFailed` when a git command fails.
pub fn workspace_folder(env: impl Into<FixtureEnv>, root: &Path) -> Result<WorkspaceFolder> {
    if root.exists() {
        let mut entries = std::fs::read_dir(root).ctx("read directory", root)?;
        if entries.next().is_some() {
            return Err(invalid(format!(
                "{} must be absent or an empty directory",
                root.display()
            )));
        }
    }
    std::fs::create_dir_all(root).ctx("create directory", root)?;
    let mut b = Builder {
        env: env.into(),
        dates: DateSequence::new(),
    };
    let folder = WorkspaceFolder {
        root: root.to_path_buf(),
        shop_api: root.join("shop/api"),
        shop_web: root.join("shop/web"),
        web_remote: root.join(".remotes/web.git"),
        tools_scripts: root.join("tools/scripts"),
        api_hotfix: root.join("shop/api-hotfix"),
        archive_site: root.join("archive/site.git"),
        deep_far: root.join("deep/a/b/c/d/e/far"),
        notes: root.join("notes"),
        node_modules_pkg: root.join("node_modules/pkg"),
        linked_tool: root.join(".linked/tool"),
        tool_link: cfg!(unix).then(|| root.join("tool-link")),
    };

    // shop/api: main, two commits, three uncommitted changes.
    let api = &folder.shop_api;
    b.init(api, "main")?;
    b.commit(
        api,
        &[
            ("README.md", "# Shop API\n"),
            ("src/server.txt", "listen 8080\n"),
        ],
        "Start the shop API",
    )?;
    b.commit(
        api,
        &[("src/orders.txt", "GET /orders\n")],
        "Add the orders endpoint",
    )?;
    write(&api.join("README.md"), "# Shop API\n\nOrders and carts.\n")?;
    write(&api.join("src/payments.txt"), "POST /payments\n")?;
    b.git(api, &["add", "--", "src/payments.txt"])?;
    write(&api.join("scratch.txt"), "notes to self\n")?;

    // shop/api-hotfix: a linked worktree of shop/api.
    b.git(
        api,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "hotfix/1.2",
            &text_of(&folder.api_hotfix),
        ],
    )?;

    // shop/web: feat/cart, pushed to a bare upstream, then two commits ahead.
    let web = &folder.shop_web;
    b.init(web, "feat/cart")?;
    b.commit(
        web,
        &[("index.html", "<main>Shop</main>\n")],
        "Cart page skeleton",
    )?;
    std::fs::create_dir_all(&folder.web_remote).ctx("create directory", &folder.web_remote)?;
    b.git(&folder.web_remote, &["init", "-q", "--bare"])?;
    b.git(
        web,
        &["remote", "add", "origin", &text_of(&folder.web_remote)],
    )?;
    b.git(web, &["push", "-q", "-u", "origin", "feat/cart"])?;
    b.commit(
        web,
        &[("cart.html", "<button>Add to cart</button>\n")],
        "Add to cart button",
    )?;
    b.commit(web, &[("totals.html", "<p>Total</p>\n")], "Cart totals")?;

    // tools/scripts: detached HEAD with one change.
    let scripts = &folder.tools_scripts;
    b.init(scripts, "main")?;
    b.commit(scripts, &[("deploy.sh", "echo deploy\n")], "Deploy script")?;
    b.commit(scripts, &[("lint.sh", "echo lint\n")], "Lint script")?;
    b.git(scripts, &["checkout", "-q", "--detach", "HEAD~1"])?;
    write(&scripts.join("deploy.sh"), "echo deploy --dry-run\n")?;

    // archive/site.git: bare, holding shop/api's main.
    std::fs::create_dir_all(&folder.archive_site).ctx("create directory", &folder.archive_site)?;
    b.git(&folder.archive_site, &["init", "-q", "--bare"])?;
    b.git(api, &["push", "-q", &text_of(&folder.archive_site), "main"])?;

    // deep/a/b/c/d/e/far: 7 levels down.
    b.init(&folder.deep_far, "main")?;
    b.commit(&folder.deep_far, &[("far.txt", "far away\n")], "Far away")?;

    // notes: a plain folder.
    write(&folder.notes.join("todo.md"), "- scan the folder\n")?;
    write(&folder.notes.join("ideas.txt"), "more repositories\n")?;

    // node_modules/pkg: never listed.
    b.init(&folder.node_modules_pkg, "main")?;

    // .linked/tool, and on Unix the link tool-link to it.
    b.init(&folder.linked_tool, "main")?;
    b.commit(
        &folder.linked_tool,
        &[("tool.txt", "a tool\n")],
        "A linked tool",
    )?;
    #[cfg(unix)]
    {
        let link = root.join("tool-link");
        std::os::unix::fs::symlink(".linked/tool", &link).ctx("create link", &link)?;
    }
    Ok(folder)
}
