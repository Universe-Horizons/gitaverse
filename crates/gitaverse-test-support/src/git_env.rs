//! An isolated environment for running real git in tests.
//!
//! Port of `packages/git-fixtures/src/{env,dates,git-runner}.ts`. Every test that runs git gets a
//! temporary `HOME` with a pinned global config, `GIT_CONFIG_NOSYSTEM=1`, no inherited `GIT_*`
//! variable and counter-based dates, so object ids are identical across runs and operating
//! systems and the developer's own configuration, credentials, SSH and GPG setup are never used.
//!
//! The runner here is synchronous (`std::process::Command`) on purpose: it builds fixtures, it is
//! not the code under test. Code under test spawns git through `gitaverse-git-exec`.

use std::cell::Cell;
use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

use tempfile::TempDir;

/// 2024-01-01T00:00:00Z in epoch seconds: the start of every date sequence.
pub const FIXTURE_EPOCH_SECONDS: i64 = 1_704_067_200;

/// Distance between two consecutive fixture dates.
pub const FIXTURE_DATE_STEP_SECONDS: i64 = 60;

/// Variables copied from the parent process: the minimum needed to locate and run programs.
const PASS_THROUGH: &[&str] = &[
    "PATH",
    "Path",
    "PATHEXT",
    "SystemRoot",
    "SYSTEMROOT",
    "windir",
    "ComSpec",
    "TEMP",
    "TMP",
    "TMPDIR",
];

/// Every variable the isolated environment always sets (mirrors `PINNED_ENV_KEYS` in TS).
pub const PINNED_ENV_KEYS: &[&str] = &[
    "HOME",
    "USERPROFILE",
    "XDG_CONFIG_HOME",
    "GIT_CONFIG_GLOBAL",
    "GIT_CONFIG_NOSYSTEM",
    "GIT_TERMINAL_PROMPT",
    "GIT_EDITOR",
    "GIT_SEQUENCE_EDITOR",
    "GIT_MERGE_AUTOEDIT",
    "GIT_PAGER",
    "PAGER",
    "GIT_ASKPASS",
    "GIT_ATTR_NOSYSTEM",
    "LC_ALL",
    "LANG",
    "LANGUAGE",
    "TZ",
];

/// Options for [`IsolatedGitEnv::with_options`].
#[derive(Debug, Clone, Default)]
pub struct IsolatedGitEnvOptions {
    /// Git executable. Default: `GITAVERSE_TEST_GIT`, then `git` from `PATH` (on macOS the
    /// binary behind the `/usr/bin/git` shim).
    pub git: Option<OsString>,
    /// Pinned `core.autocrlf`. Default false.
    pub autocrlf: bool,
    /// Extra global config entries, `section.name` (or `section.sub.name`) to value.
    pub extra_config: Vec<(String, String)>,
}

/// Output of one git invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GitRun {
    /// Raw standard output.
    pub stdout: Vec<u8>,
    /// Standard error, decoded lossily.
    pub stderr: String,
    /// Exit code, or -1 when the process was killed by a signal.
    pub code: i32,
}

impl GitRun {
    /// Standard output decoded lossily, with one trailing newline removed.
    pub fn stdout_text(&self) -> String {
        let text = String::from_utf8_lossy(&self.stdout);
        text.strip_suffix('\n').unwrap_or(&text).to_owned()
    }
}

/// A temporary `HOME` with a pinned global git config. Dropping it removes every file it created,
/// unless `GITAVERSE_TEST_KEEP_TMP=1` is set.
#[derive(Debug)]
pub struct IsolatedGitEnv {
    root: PathBuf,
    // Owns the directory; `None` when GITAVERSE_TEST_KEEP_TMP=1 asked to keep it.
    _guard: Option<TempDir>,
    home: PathBuf,
    git: OsString,
    env: BTreeMap<String, String>,
    next_date: Cell<i64>,
}

impl IsolatedGitEnv {
    /// Creates an environment with the default options. Panics if git cannot run.
    pub fn new() -> Self {
        Self::with_options(IsolatedGitEnvOptions::default())
    }

    /// Creates an environment. Panics if git cannot run or an extra config entry is invalid.
    pub fn with_options(options: IsolatedGitEnvOptions) -> Self {
        let git = options
            .git
            .or_else(|| std::env::var_os("GITAVERSE_TEST_GIT"))
            // Only the default is resolved past the shim: an explicit choice is kept as given.
            .unwrap_or_else(|| without_xcode_shim(OsString::from("git")));
        let dir = tempfile::Builder::new()
            .prefix("gitaverse-fx-")
            .tempdir()
            .expect("create a temporary directory");
        let root = resolved(dir.path());
        let guard = if keep_temporary_files() {
            let _ = dir.keep();
            None
        } else {
            Some(dir)
        };
        let home = root.join("home");
        let config_path = home.join(".gitconfig");
        fs::create_dir_all(home.join(".config")).expect("create the temporary HOME");
        fs::write(&config_path, render_global_config(options.autocrlf))
            .expect("write the pinned global config");
        let parent: BTreeMap<String, String> = std::env::vars().collect();
        let mut env = assemble_env(&home, &config_path, &parent);
        prepend_git_dir(&mut env, &git);
        let this = Self {
            root,
            _guard: guard,
            home,
            git,
            env,
            next_date: Cell::new(FIXTURE_EPOCH_SECONDS),
        };
        for (key, value) in &options.extra_config {
            assert!(!key.starts_with('-'), "invalid extra config key {key}");
            let path = config_path.to_string_lossy().into_owned();
            this.setup_ok(&["config", "--file", &path, key, value]);
        }
        this.setup_ok(&["--version"]);
        this
    }

    /// Directory that holds `home` and every repository created with [`Self::init_repo`].
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The temporary `HOME`.
    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The git executable.
    pub fn git_program(&self) -> &OsString {
        &self.git
    }

    /// The complete child environment. It contains no inherited `GIT_*` variable.
    pub fn env(&self) -> &BTreeMap<String, String> {
        &self.env
    }

    /// Returns the next date of the monotonic sequence (`YYYY-MM-DDTHH:MM:SS+0000`) and advances
    /// it by one step.
    pub fn next_date(&self) -> String {
        let value = self.next_date.get();
        self.next_date.set(value + FIXTURE_DATE_STEP_SECONDS);
        format_fixture_date(value)
    }

    /// A `Command` for git in `cwd` with exactly the isolated environment.
    pub fn command(&self, cwd: &Path) -> Command {
        let mut cmd = Command::new(&self.git);
        cmd.current_dir(cwd).env_clear().envs(&self.env);
        cmd
    }

    /// Runs `git <args>` in `cwd`; never panics on a non-zero exit status.
    pub fn run(&self, cwd: &Path, args: &[&str]) -> GitRun {
        self.run_with_stdin(cwd, args, None)
    }

    /// Runs `git <args>` in `cwd` with `stdin`; never panics on a non-zero exit status.
    /// Each call takes the next fixture date as `GIT_AUTHOR_DATE` and `GIT_COMMITTER_DATE`.
    pub fn run_with_stdin(&self, cwd: &Path, args: &[&str], stdin: Option<&[u8]>) -> GitRun {
        let date = self.next_date();
        let mut cmd = self.command(cwd);
        cmd.env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date);
        Self::execute(cmd, args, stdin)
    }

    /// Runs a setup command (no date consumed) and panics on failure.
    fn setup_ok(&self, args: &[&str]) {
        let run = Self::execute(self.command(&self.home), args, None);
        assert!(
            run.code == 0,
            "git {} failed with exit code {}: {}",
            args.join(" "),
            run.code,
            run.stderr.trim()
        );
    }

    fn execute(mut cmd: Command, args: &[&str], stdin: Option<&[u8]>) -> GitRun {
        cmd.args(args)
            .stdin(if stdin.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = cmd
            .spawn()
            .unwrap_or_else(|e| panic!("cannot run {}: {e}", cmd.get_program().display()));
        if let (Some(bytes), Some(mut pipe)) = (stdin, child.stdin.take()) {
            // A hook or an early exit can close stdin first; that is not an error here.
            let _ = pipe.write_all(bytes);
        }
        let out = child.wait_with_output().expect("wait for git");
        #[allow(unused_mut, reason = "only Unix appends the signal")]
        let mut stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        // A signal leaves no exit code and often no stderr: name it, or a failure says nothing.
        #[cfg(unix)]
        if let Some(signal) = std::os::unix::process::ExitStatusExt::signal(&out.status) {
            stderr = format!("{stderr}(git was terminated by signal {signal})");
        }
        GitRun {
            stdout: out.stdout,
            stderr,
            code: out.status.code().unwrap_or(-1),
        }
    }

    /// Like [`Self::run`] but panics with git's stderr on a non-zero exit status.
    pub fn run_ok(&self, cwd: &Path, args: &[&str]) -> GitRun {
        let run = self.run(cwd, args);
        assert!(
            run.code == 0,
            "git {} failed with exit code {}: {}",
            args.join(" "),
            run.code,
            run.stderr.trim()
        );
        run
    }

    /// Creates `<root>/<name>` and runs `git init` in it. Returns its path.
    pub fn init_repo(&self, name: &str) -> PathBuf {
        let path = self.root.join(name);
        fs::create_dir_all(&path).expect("create the repository directory");
        self.run_ok(&path, &["init", "-q"]);
        path
    }

    /// Writes `files` (repo-relative path to content), stages everything and commits with
    /// `message`. Returns the new commit id.
    pub fn commit_files(&self, repo: &Path, files: &[(&str, &[u8])], message: &str) -> String {
        for (path, content) in files {
            let target = repo.join(path);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).expect("create parent directories");
            }
            fs::write(&target, content).expect("write a fixture file");
        }
        self.run_ok(repo, &["add", "-A"]);
        self.run_ok(repo, &["commit", "-q", "--allow-empty", "-m", message]);
        self.run_ok(repo, &["rev-parse", "HEAD"]).stdout_text()
    }
}

impl Default for IsolatedGitEnv {
    fn default() -> Self {
        Self::new()
    }
}

/// True when `GITAVERSE_TEST_KEEP_TMP=1`: temporary directories are left behind for inspection.
pub fn keep_temporary_files() -> bool {
    std::env::var("GITAVERSE_TEST_KEEP_TMP").is_ok_and(|v| v == "1")
}

/// The git binary behind Apple's `/usr/bin/git` shim when `git` on `PATH` is that shim (macOS),
/// else `git` unchanged. Started from a test process that runs `FSEvents` streams, the shim
/// (an `xcrun` trampoline) is now and then killed by `SIGKILL` at launch with nothing on stderr
/// (`watcher_int`, about one run in three on macOS 27); the Xcode or Command Line Tools git it
/// would exec never is. Running that binary directly is the same git without the trampoline.
fn without_xcode_shim(git: OsString) -> OsString {
    static REAL: OnceLock<Option<OsString>> = OnceLock::new();
    if !cfg!(target_os = "macos") || git != "git" {
        return git;
    }
    REAL.get_or_init(|| {
        let path = std::env::var_os("PATH")?;
        let first = std::env::split_paths(&path)
            .map(|dir| dir.join("git"))
            .find(|candidate| candidate.is_file())?;
        if first != Path::new("/usr/bin/git") {
            return None;
        }
        let out = Command::new("xcrun")
            .args(["--find", "git"])
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output()
            .ok()?;
        let found = String::from_utf8(out.stdout).ok()?;
        let found = Path::new(found.trim());
        (out.status.success() && found.is_absolute() && found.is_file())
            .then(|| found.as_os_str().to_owned())
    })
    .clone()
    .unwrap_or(git)
}

/// Puts the directory of an explicit git executable (`GITAVERSE_TEST_GIT=/opt/git/bin/git`)
/// first on `PATH`, so code that locates `git` on `PATH` (the locator, hooks and aliases that run
/// `git`) finds the git under test rather than the system one. A bare program name changes
/// nothing.
fn prepend_git_dir(env: &mut BTreeMap<String, String>, git: &OsString) {
    let Some(dir) = Path::new(git)
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
    else {
        return;
    };
    let key = if env.contains_key("PATH") || !env.contains_key("Path") {
        "PATH"
    } else {
        "Path"
    };
    let mut dirs = vec![dir.to_path_buf()];
    if let Some(old) = env.get(key) {
        dirs.extend(std::env::split_paths(old));
    }
    if let Ok(joined) = std::env::join_paths(dirs) {
        env.insert(key.to_owned(), joined.to_string_lossy().into_owned());
    }
}

/// Pure assembly of the child environment: pinned keys plus a short list of parent variables.
pub fn assemble_env(
    home: &Path,
    config_path: &Path,
    parent: &BTreeMap<String, String>,
) -> BTreeMap<String, String> {
    let mut env = BTreeMap::new();
    for key in PASS_THROUGH {
        if let Some(value) = parent.get(*key) {
            env.insert((*key).to_owned(), value.clone());
        }
    }
    let home_str = home.to_string_lossy().into_owned();
    let pinned = [
        ("HOME", home_str.clone()),
        ("USERPROFILE", home_str),
        (
            "XDG_CONFIG_HOME",
            home.join(".config").to_string_lossy().into_owned(),
        ),
        (
            "GIT_CONFIG_GLOBAL",
            config_path.to_string_lossy().into_owned(),
        ),
        ("GIT_CONFIG_NOSYSTEM", "1".to_owned()),
        ("GIT_TERMINAL_PROMPT", "0".to_owned()),
        ("GIT_EDITOR", "true".to_owned()),
        ("GIT_SEQUENCE_EDITOR", "true".to_owned()),
        ("GIT_MERGE_AUTOEDIT", "no".to_owned()),
        ("GIT_PAGER", "cat".to_owned()),
        ("PAGER", "cat".to_owned()),
        ("GIT_ASKPASS", "true".to_owned()),
        ("GIT_ATTR_NOSYSTEM", "1".to_owned()),
        ("LC_ALL", "C".to_owned()),
        ("LANG", "C".to_owned()),
        ("LANGUAGE", "C".to_owned()),
        ("TZ", "UTC".to_owned()),
    ];
    for (key, value) in pinned {
        env.insert(key.to_owned(), value);
    }
    env
}

/// Content of the pinned global git config (same as `renderGlobalConfig` in TS).
pub fn render_global_config(autocrlf: bool) -> String {
    let mut lines = vec![
        "[user]",
        "\tname = Fixture User",
        "\temail = fixture@example.com",
        "[init]",
        "\tdefaultBranch = main",
        "[core]",
        if autocrlf {
            "\tautocrlf = true"
        } else {
            "\tautocrlf = false"
        },
        "\tsafecrlf = false",
        "\tfsmonitor = false",
        "\tuntrackedCache = false",
        "\tlongpaths = true",
        "\teditor = true",
        "\tpager = cat",
        "[commit]",
        "\tgpgsign = false",
        "[tag]",
        "\tgpgsign = false",
        "\tforceSignAnnotated = false",
        "[gc]",
        "\tauto = 0",
        "[maintenance]",
        "\tauto = false",
        "[advice]",
        "\tdetachedHead = false",
        "\tstatusHints = false",
        "\tcommitBeforeMerge = false",
        "[color]",
        "\tui = false",
        "[merge]",
        "\tconflictStyle = merge",
        "[pull]",
        "\trebase = false",
        "[rerere]",
        "\tenabled = false",
        "[protocol \"file\"]",
        "\tallow = always",
        "[safe]",
        "\tdirectory = *",
    ];
    if cfg!(target_os = "macos") {
        // An empty helper clears the helpers of earlier files: Apple Git reads its built-in
        // config (`credential.helper = osxkeychain`) even with `GIT_CONFIG_NOSYSTEM`, and a test
        // must never reach the developer's keychain. Elsewhere the config stays as recorded in
        // the golden corpus (`git config --list` lists every global entry).
        lines.extend(["[credential]", "\thelper ="]);
    }
    lines.push("");
    lines.join("\n")
}

/// Formats epoch seconds as `YYYY-MM-DDTHH:MM:SS+0000` (ISO 8601, fixed UTC offset).
pub fn format_fixture_date(epoch_seconds: i64) -> String {
    let days = epoch_seconds.div_euclid(86_400);
    let secs = epoch_seconds.rem_euclid(86_400);
    let (year, month, day) = civil_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}+0000",
        secs / 3600,
        (secs % 3600) / 60,
        secs % 60
    )
}

/// Days since 1970-01-01 to a proleptic Gregorian date (Howard Hinnant's algorithm).
fn civil_from_days(days: i64) -> (i64, i64, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Resolves symlinks (macOS `/tmp` is one and git reports resolved paths). Not on Windows, where
/// `canonicalize` returns verbatim `\\?\` paths that git does not accept everywhere.
fn resolved(path: &Path) -> PathBuf {
    if cfg!(windows) {
        path.to_path_buf()
    } else {
        fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_fixture_dates_like_the_typescript_sequence() {
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS),
            "2024-01-01T00:00:00+0000"
        );
        assert_eq!(
            format_fixture_date(FIXTURE_EPOCH_SECONDS + 60),
            "2024-01-01T00:01:00+0000"
        );
        assert_eq!(format_fixture_date(951_782_400), "2000-02-29T00:00:00+0000");
        assert_eq!(format_fixture_date(0), "1970-01-01T00:00:00+0000");
        assert_eq!(format_fixture_date(-1), "1969-12-31T23:59:59+0000");
    }

    #[test]
    fn assembled_env_pins_config_and_drops_git_variables() {
        let parent: BTreeMap<String, String> = [
            ("PATH", "/usr/bin"),
            ("GIT_DIR", "/elsewhere"),
            ("GIT_CONFIG_GLOBAL", "/home/me/.gitconfig"),
            ("SSH_AUTH_SOCK", "/run/agent"),
            ("HOME", "/home/me"),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        let env = assemble_env(Path::new("/tmp/h"), Path::new("/tmp/h/.gitconfig"), &parent);
        assert_eq!(env.get("PATH").map(String::as_str), Some("/usr/bin"));
        assert_eq!(env.get("HOME").map(String::as_str), Some("/tmp/h"));
        assert_eq!(
            env.get("GIT_CONFIG_GLOBAL").map(String::as_str),
            Some("/tmp/h/.gitconfig")
        );
        assert_eq!(
            env.get("GIT_CONFIG_NOSYSTEM").map(String::as_str),
            Some("1")
        );
        assert!(!env.contains_key("GIT_DIR"));
        assert!(!env.contains_key("SSH_AUTH_SOCK"));
        for key in PINNED_ENV_KEYS {
            assert!(env.contains_key(*key), "{key} is pinned");
        }
    }

    #[test]
    fn global_config_pins_identity_and_branch() {
        let config = render_global_config(false);
        assert!(config.contains("defaultBranch = main"));
        assert!(config.contains("gpgsign = false"));
        assert!(render_global_config(true).contains("autocrlf = true"));
    }

    #[test]
    fn global_config_clears_credential_helpers_only_on_macos() {
        let config = render_global_config(false);
        // Only Apple Git brings a helper of its own; elsewhere the recorded corpus has none.
        assert_eq!(config.contains("[credential]"), cfg!(target_os = "macos"));
        assert!(config.ends_with('\n'));
    }
}
