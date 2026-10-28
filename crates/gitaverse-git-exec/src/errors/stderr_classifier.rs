//! [`StderrClassifier`]: maps a failed git invocation (exit code or signal plus stderr) to an
//! [`AppError`] through an ordered chain of matchers (architecture.md §10.5). Anything
//! unmatched is `GitFailed` with the redacted stderr tail kept for diagnostics. Port of
//! `errors/stderr-classifier.ts`.
//!
//! The patterns are the TypeScript regular expressions. They are compiled in CRLF mode
//! (`(?R)`), so `.` stops at `\r` as in JavaScript and, with the multi-line flag (`(?m)`), `^`
//! and `$` also match next to a lone `\r` (progress lines).

use std::fmt;
use std::sync::{Arc, LazyLock};

use gitaverse_kernel::{AppError, ErrorCode, Message, STDERR_TAIL_MAX};
use regex::Regex;

use crate::command::{GitCommand, subcommand_root};

/// What a matcher sees.
#[derive(Debug, Clone, Copy)]
pub struct StderrInput<'a> {
    /// The command that failed.
    pub cmd: &'a GitCommand,
    /// Exit code, `None` when killed by a signal.
    pub exit_code: Option<i32>,
    /// The terminating signal.
    pub signal: Option<&'a str>,
    /// Decoded stderr.
    pub stderr: &'a str,
    /// Tail of stdout (some porcelain commands report failures there, e.g. `nothing to
    /// commit`).
    pub stdout: &'a str,
}

/// A custom predicate of a matcher.
pub type StderrPredicate = Arc<dyn Fn(&StderrInput<'_>) -> bool + Send + Sync>;

/// One link of the chain: when it matches, the classifier builds an error with `code`.
#[derive(Clone)]
pub struct StderrMatcher {
    /// Stable identifier (tests, diagnostics); stored in the `matcher` detail.
    pub id: String,
    /// The error code.
    pub code: ErrorCode,
    /// The user-facing message.
    pub message: Message,
    /// Overrides the default retryability of `code`.
    pub retryable: Option<bool>,
    /// Extra, fixed details (e.g. `reason = noUpstream`).
    pub details: Vec<(String, String)>,
    /// Patterns tested against stderr; any match selects the matcher.
    pub stderr: Vec<Regex>,
    /// Patterns tested against the stdout tail (only when listed).
    pub stdout: Vec<Regex>,
    /// Restricts the matcher to these subcommand roots.
    pub subcommands: Option<Vec<String>>,
    /// Custom predicate (instead of, or in addition to, the patterns).
    pub when: Option<StderrPredicate>,
}

impl fmt::Debug for StderrMatcher {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StderrMatcher")
            .field("id", &self.id)
            .field("code", &self.code)
            .field("message", &self.message)
            .field("retryable", &self.retryable)
            .field("details", &self.details)
            .field("stderr", &self.stderr)
            .field("stdout", &self.stdout)
            .field("subcommands", &self.subcommands)
            .field("when", &self.when.is_some())
            .finish()
    }
}

impl StderrMatcher {
    /// A matcher with no patterns, details, filter or predicate (it never matches until some
    /// are added).
    pub fn new(id: impl Into<String>, code: ErrorCode, message: Message) -> Self {
        Self {
            id: id.into(),
            code,
            message,
            retryable: None,
            details: Vec::new(),
            stderr: Vec::new(),
            stdout: Vec::new(),
            subcommands: None,
            when: None,
        }
    }

    fn accepts(&self, input: &StderrInput<'_>, root: &str) -> bool {
        if let Some(subs) = &self.subcommands
            && !subs.iter().any(|s| s == root)
        {
            return false;
        }
        if let Some(when) = &self.when
            && !when(input)
        {
            return false;
        }
        if self.stderr.is_empty() && self.stdout.is_empty() {
            return self.when.is_some();
        }
        self.stderr.iter().any(|p| p.is_match(input.stderr))
            || self.stdout.iter().any(|p| p.is_match(input.stdout))
    }
}

/// A pattern of the default chain: its source and whether it has the JavaScript `m` flag.
struct Pattern(&'static str, bool);

/// One default matcher before compilation.
struct Spec {
    id: &'static str,
    key: &'static str,
    code: ErrorCode,
    fallback: &'static str,
    retryable: Option<bool>,
    details: &'static [(&'static str, &'static str)],
    stderr: &'static [Pattern],
    stdout: &'static [Pattern],
    subcommands: Option<&'static [&'static str]>,
}

macro_rules! spec {
    ($id:literal, $code:ident, $fallback:literal, { $($field:ident : $value:expr),* $(,)? }) => {
        Spec {
            id: $id,
            key: concat!("error.git.", $id),
            code: ErrorCode::$code,
            fallback: $fallback,
            $($field: $value,)*
            ..Spec::EMPTY
        }
    };
}

impl Spec {
    const EMPTY: Self = Self {
        id: "",
        key: "",
        code: ErrorCode::GitFailed,
        fallback: "",
        retryable: None,
        details: &[],
        stderr: &[],
        stdout: &[],
        subcommands: None,
    };
}

const M: bool = true;
const NO_M: bool = false;

/// The default chain, most specific first. Patterns follow git 2.39–2.47 message texts
/// (`LC_ALL=C`); every one is anchored to a git-specific phrase so hook output or commit text
/// that merely contains a word like "conflict" or "rejected" does not match (asserted by the
/// benign corpus).
static SPECS: &[Spec] = &[
    spec!("dubiousOwnership", NotARepository,
        "Git refuses to use this repository because it is owned by another user.", {
        details: &[("reason", "dubiousOwnership")],
        stderr: &[
            Pattern(r"detected dubious ownership in repository", NO_M),
            Pattern(r"^fatal: unsafe repository", M),
        ],
    }),
    spec!("notARepository", NotARepository, "This folder is not a git repository.", {
        stderr: &[
            Pattern(r"^fatal: not a git repository", M),
            Pattern(r"^fatal: this operation must be run in a work tree", M),
        ],
    }),
    spec!("casFailed", PreconditionFailed, "A reference changed since it was read.", {
        details: &[("reason", "refChanged")],
        stderr: &[
            Pattern(r"cannot lock ref '[^']*': is at [0-9a-f]+ but expected [0-9a-f]+", NO_M),
            Pattern(r"cannot lock ref '[^']*': reference already exists", NO_M),
            Pattern(r"cannot lock ref '[^']*': reference is missing but expected", NO_M),
        ],
    }),
    spec!("lockHeld", IndexLocked, "Another git process holds a lock in this repository.", {
        stderr: &[
            Pattern(r"Unable to create '[^']*\.lock': File exists", NO_M),
            Pattern(r"^fatal: Unable to create .*\.lock.*File exists", M),
            Pattern(r"Another git process seems to be running in this repository", NO_M),
            Pattern(r"could not lock config file .*: File exists", NO_M),
            Pattern(r"cannot lock ref '[^']*': Unable to create '[^']*\.lock': File exists", NO_M),
        ],
    }),
    spec!("operationInProgress", OperationInProgress, "Another git operation is in progress.", {
        stderr: &[
            Pattern(r"You have not concluded your (?:merge|cherry-pick|revert)", NO_M),
            Pattern(r"^fatal: It seems that there is already a rebase-(?:merge|apply) directory", M),
            Pattern(r"^error: (?:cherry-pick|revert) is already in progress", M),
            Pattern(r"You are in the middle of an am session", NO_M),
            Pattern(r"^fatal: You are in the middle of a (?:merge|cherry-pick|revert)", M),
            Pattern(r"^fatal: There is no merge to abort \(MERGE_HEAD missing\)", M),
        ],
    }),
    spec!("unrelatedHistories", UnrelatedHistories, "The branches have no common history.", {
        stderr: &[Pattern(r"^fatal: refusing to merge unrelated histories", M)],
    }),
    spec!("staleInfo", StaleInfo, "The remote branch changed since it was last fetched.", {
        stderr: &[Pattern(r"^ ! \[rejected\] .*\(stale info\)", M)],
    }),
    spec!("protectedBranch", HookRejected,
        "The remote refused the update of a protected branch.", {
        details: &[("reason", "protectedBranch")],
        stderr: &[
            Pattern(r"^remote: error: GH006: Protected branch update failed", M),
            Pattern(r"You are not allowed to (?:push code to|force push code to) (?:a )?protected branch", NO_M),
            Pattern(r"\(protected branch hook declined\)", NO_M),
        ],
    }),
    spec!("hookRejected", HookRejected, "A git hook rejected the operation.", {
        stderr: &[
            Pattern(r"\[remote rejected\] .*\(.*hook declined\)", NO_M),
            Pattern(r"^error: failed to push some refs[\s\S]*hook declined", M),
            Pattern(r"^The pre-rebase hook refused to rebase\.", M),
            Pattern(r"^error: failed to run (?:pre-push|post-checkout|pre-commit|commit-msg|pre-merge-commit) hook", M),
            Pattern(r"^error: could not run hook ", M),
        ],
    }),
    spec!("nonFastForward", NonFastForward, "The update is not a fast-forward.", {
        stderr: &[
            Pattern(r"^ ! \[rejected\] .*\((?:non-fast-forward|fetch first|already exists)\)", M),
            Pattern(r"Updates were rejected because the (?:tip of your current branch is behind|remote contains work)", NO_M),
            Pattern(r"^fatal: Not possible to fast-forward, aborting\.", M),
            Pattern(r"^hint: Diverging branches can't be fast-forwarded", M),
        ],
    }),
    spec!("authFailed", AuthFailed, "Authentication with the remote failed.", {
        stderr: &[
            Pattern(r"^fatal: Authentication failed for ", M),
            Pattern(r"Permission denied \((?:publickey|password|keyboard-interactive)[^)]*\)", NO_M),
            Pattern(r"^fatal: could not read (?:Username|Password) for ", M),
            Pattern(r"terminal prompts disabled", NO_M),
            Pattern(r"^remote: (?:Invalid username or password|HTTP Basic: Access denied)", M),
            Pattern(r"The requested URL returned error: 40[13]", NO_M),
            Pattern(r"^Host key verification failed\.", M),
        ],
    }),
    spec!("wouldOverwrite", WouldOverwrite, "Local changes would be overwritten.", {
        stderr: &[
            Pattern(r"^error: Your local changes to the following files would be overwritten by", M),
            Pattern(r"^error: The following untracked working tree files would be (?:overwritten|removed) by", M),
            Pattern(r"^error: Your local changes would be overwritten by (?:cherry-pick|revert)", M),
            Pattern(r"^error: [^\n]*: already exists in working directory", M),
            Pattern(r" already exists, no checkout$", M),
        ],
    }),
    spec!("unstagedChanges", UnstagedChanges, "There are unstaged changes.", {
        stderr: &[
            Pattern(r"^error: cannot (?:pull with rebase|rebase): You have unstaged changes\.", M),
            Pattern(r"^error: cannot (?:pull with rebase|rebase): Your index contains uncommitted changes\.", M),
            Pattern(r"^error: Cannot (?:pull with rebase|rebase): You have unstaged changes", M),
        ],
    }),
    spec!("conflict", Conflict, "The operation stopped with conflicts.", {
        stderr: &[
            Pattern(r"^CONFLICT \(", M),
            Pattern(r"(?:^|\r)error: could not apply [0-9a-f]+", M),
            Pattern(r"^Could not apply [0-9a-f]+\.\.\.", M),
            Pattern(r"^error: Committing is not possible because you have unmerged files\.", M),
            Pattern(r"^error: (?:Pulling|Merging|Reverting|Cherry-picking|Committing) is not possible because you have unmerged files", M),
            Pattern(r"you need to resolve your current index first", NO_M),
            Pattern(r"^error: patch failed: ", M),
            Pattern(r"^error: [^\n]*: patch does not apply", M),
            Pattern(r": needs merge$", M),
            Pattern(r"^Automatic merge failed; fix conflicts", M),
        ],
    }),
    // Merge-like porcelain reports conflicts on stdout; restricted so that arbitrary output (a
    // log subject starting with "CONFLICT (") is never read as a conflict.
    spec!("conflictReport", Conflict, "The operation stopped with conflicts.", {
        subcommands: Some(&[
            "merge", "pull", "stash", "cherry-pick", "revert", "rebase", "checkout", "switch",
        ]),
        stdout: &[
            Pattern(r"^CONFLICT \(", M),
            Pattern(r"^Automatic merge failed; fix conflicts", M),
            Pattern(r": needs merge$", M),
        ],
    }),
    spec!("nothingToCommit", NothingToCommit, "There is nothing to commit.", {
        subcommands: Some(&["commit", "stash", "merge", "cherry-pick", "revert"]),
        stderr: &[
            Pattern(r"^nothing to commit", M),
            Pattern(r"^nothing added to commit", M),
            Pattern(r"^No local changes to save", M),
        ],
        stdout: &[
            Pattern(r"^nothing to commit", M),
            Pattern(r"^nothing added to commit but untracked files present", M),
            Pattern(r"^no changes added to commit", M),
            Pattern(r"^No local changes to save", M),
        ],
    }),
    spec!("detachedHead", DetachedHead, "HEAD is not on a branch.", {
        stderr: &[
            Pattern(r"^(?:fatal: )?You are not currently on a branch\.", M),
            Pattern(r"when it does not point to any branch", NO_M),
            Pattern(r"^fatal: ref HEAD is not a symbolic ref", M),
            Pattern(r"^fatal: HEAD does not point to a branch", M),
        ],
    }),
    spec!("unbornBranch", PreconditionFailed, "The current branch has no commits yet.", {
        details: &[("reason", "unbornBranch")],
        stderr: &[
            Pattern(r"^fatal: You are on a branch yet to be born", M),
            Pattern(r"^fatal: your current branch '[^']*' does not have any commits yet", M),
        ],
    }),
    spec!("noUpstream", PreconditionFailed, "The branch has no upstream branch.", {
        details: &[("reason", "noUpstream")],
        stderr: &[
            Pattern(r"^fatal: The current branch \S+ has no upstream branch\.", M),
            Pattern(r"^There is no tracking information for the current branch\.", M),
            Pattern(r"^fatal: no upstream configured for branch", M),
        ],
    }),
    spec!("notFullyMerged", PreconditionFailed, "The branch is not fully merged.", {
        details: &[("reason", "notFullyMerged")],
        // Git 2.45+ dropped the trailing period (and adds a hint line).
        stderr: &[Pattern(r"^error: [Tt]he branch '[^']*' is not fully merged", M)],
    }),
    spec!("branchCheckedOut", PreconditionFailed, "The branch is checked out in a worktree.", {
        details: &[("reason", "branchCheckedOut")],
        stderr: &[
            Pattern(r"^error: Cannot delete branch '[^']*' checked out at", M),
            Pattern(r"^error: cannot delete branch '[^']*' used by worktree at", M),
            Pattern(r"^fatal: '[^']*' is already (?:checked out|used by worktree) at", M),
            Pattern(r"^fatal: refusing to fetch into branch '[^']*' checked out at", M),
        ],
    }),
    spec!("alreadyExists", PreconditionFailed, "The name already exists.", {
        details: &[("reason", "alreadyExists")],
        stderr: &[
            Pattern(r"^fatal: a branch named '[^']*' already exists", M),
            Pattern(r"^fatal: tag '[^']*' already exists", M),
            Pattern(r"^fatal: '[^']*' already exists", M),
            Pattern(r"^error: remote \S+ already exists\.", M),
        ],
    }),
    spec!("localModifications", PreconditionFailed, "The file has local modifications.", {
        details: &[("reason", "localModifications")],
        stderr: &[Pattern(
            r"^error: the following files? (?:has|have) (?:local modifications|staged content different from both the file and the HEAD|changes staged in the index)",
            M,
        )],
    }),
    spec!("identityUnknown", PreconditionFailed,
        "The commit author identity is not configured.", {
        details: &[("reason", "identityUnknown")],
        stderr: &[
            Pattern(r"^\*\*\* Please tell me who you are\.", M),
            Pattern(r"^fatal: empty ident name", M),
            Pattern(r"^fatal: unable to auto-detect email address", M),
        ],
    }),
    spec!("signingFailed", PreconditionFailed, "Signing failed.", {
        details: &[("reason", "signingFailed")],
        stderr: &[
            Pattern(r"^error: gpg failed to sign the data", M),
            Pattern(r"^error: (?:ssh|x509) failed to sign", M),
        ],
    }),
    spec!("unknownRevision", UnknownRevision, "The revision does not exist.", {
        stderr: &[
            Pattern(r"^fatal: ambiguous argument '[^']*': unknown revision or path not in the working tree", M),
            Pattern(r"^fatal: bad revision '", M),
            Pattern(r"^fatal: invalid reference: ", M),
            Pattern(r"^fatal: Needed a single revision", M),
            Pattern(r"^fatal: [Nn]ot a valid object name", M),
            Pattern(r"^fatal: invalid object name ", M),
            Pattern(r"^fatal: bad object ", M),
            Pattern(r"^fatal: not a valid ref", M),
            Pattern(r"^fatal: unable to read tree ", M),
            Pattern(r"^error: [^\n]* is not a valid reference", M),
            Pattern(r" - not something we can merge$", M),
            Pattern(r"^fatal: no such ref: ", M),
            Pattern(r"^fatal: [^\n]*: not a valid SHA1", M),
        ],
    }),
    spec!("notFound", NotFound, "The item does not exist.", {
        stderr: &[
            Pattern(r"^error: pathspec '[^']*' did not match any file\(s\) known to git", M),
            Pattern(r"^fatal: pathspec '[^']*' did not match any files", M),
            Pattern(r"^fatal: path '[^']*' does not exist in '[^']*'", M),
            Pattern(r"^fatal: path '[^']*' exists on disk, but not in '[^']*'", M),
            Pattern(r"^error: branch '[^']*' not found\.?$", M),
            Pattern(r"^error: tag '[^']*' not found\.?$", M),
            Pattern(r"^(?:error|fatal): No such remote", M),
            Pattern(r"^No stash entries found\.", M),
            Pattern(r"^error: [^\n]* is not a stash-like commit", M),
            Pattern(r"^fatal: '[^']*' does not appear to be a git repository", M),
            Pattern(r"^fatal: couldn't find remote ref ", M),
            Pattern(r"^fatal: '[^']*' is not a working tree", M),
            Pattern(r"^fatal: Path '[^']*' does not exist", M),
            Pattern(r"^fatal: no such path ", M),
        ],
    }),
    spec!("invalidArgument", InvalidArgument, "Git rejected an argument.", {
        stderr: &[
            Pattern(r"^error: unknown (?:option|switch) ", M),
            Pattern(r"^fatal: unrecognized argument: ", M),
            Pattern(r"^fatal: '[^']*' is not a valid branch name", M),
            Pattern(r"^fatal: '[^']*' is not a valid tag name", M),
            Pattern(r"^error: invalid key: ", M),
            Pattern(r"^error: key does not contain a section: ", M),
            Pattern(r"^fatal: option '[^']*' must come before non-option arguments", M),
            Pattern(r"^usage: git ", M),
        ],
    }),
    spec!("unsupported", Unsupported, "This git does not support the operation.", {
        stderr: &[
            Pattern(r"^git: '[^']*' is not a git command\.", M),
            Pattern(r"^fatal: unknown value for config '[^']*'", M),
        ],
    }),
    spec!("network", Io, "The remote could not be reached.", {
        retryable: Some(true),
        details: &[("reason", "network")],
        stderr: &[
            Pattern(r"Could not resolve host", NO_M),
            Pattern(r"^fatal: unable to access '[^']*': ", M),
            Pattern(r"Connection (?:timed out|refused|reset by peer)", NO_M),
            Pattern(r"^fatal: the remote end hung up unexpectedly", M),
            Pattern(r"^error: RPC failed", M),
            Pattern(r"^fatal: Could not read from remote repository\.", M),
        ],
    }),
    spec!("io", Io, "A file system error occurred.", {
        stderr: &[
            Pattern(r"No space left on device", NO_M),
            Pattern(r"Read-only file system", NO_M),
            Pattern(r"^(?:error|fatal): unable to (?:write|create|unlink|open) ", M),
            Pattern(r"^error: unable to unlink old ", M),
            Pattern(r"^fatal: (?:loose|packed) object [0-9a-f]+ .*is corrupt", M),
            Pattern(r"^error: object file .* is empty", M),
            Pattern(r"^fatal: index file (?:smaller than expected|corrupt)", M),
            Pattern(r"^fatal: [^\n]*: Permission denied$", M),
            Pattern(r"^error: [^\n]*: Permission denied$", M),
            Pattern(r"^fatal: Out of memory", M),
        ],
    }),
];

/// Compiles a JavaScript pattern with its `m` flag into an equivalent [`Regex`].
///
/// # Errors
///
/// The regex error when `source` is not a valid pattern.
pub fn js_regex(source: &str, multiline: bool) -> Result<Regex, regex::Error> {
    let flags = if multiline { "(?mR)" } else { "(?R)" };
    Regex::new(&format!("{flags}{source}"))
}

fn compile(patterns: &[Pattern]) -> Vec<Regex> {
    patterns
        .iter()
        .filter_map(|Pattern(source, multiline)| {
            let compiled = js_regex(source, *multiline);
            // The chain is constant and every pattern is exercised by the unit tests, so a
            // failure here is a defect caught there; production skips the pattern.
            debug_assert!(compiled.is_ok(), "invalid default pattern {source}");
            compiled.ok()
        })
        .collect()
}

static DEFAULT_MATCHERS: LazyLock<Vec<StderrMatcher>> = LazyLock::new(|| {
    SPECS
        .iter()
        .map(|spec| StderrMatcher {
            id: spec.id.to_owned(),
            code: spec.code,
            message: Message::new(spec.key, spec.fallback),
            retryable: spec.retryable,
            details: spec
                .details
                .iter()
                .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
                .collect(),
            stderr: compile(spec.stderr),
            stdout: compile(spec.stdout),
            subcommands: spec
                .subcommands
                .map(|subs| subs.iter().map(|s| (*s).to_owned()).collect()),
            when: None,
        })
        .collect()
});

/// The default chain, most specific first.
pub fn default_stderr_matchers() -> &'static [StderrMatcher] {
    &DEFAULT_MATCHERS
}

/// The last `max` bytes of `text`, starting on a character boundary.
pub(crate) fn tail(text: &str, max: usize) -> &str {
    if text.len() <= max {
        return text;
    }
    let mut start = text.len() - max;
    while !text.is_char_boundary(start) {
        start += 1;
    }
    &text[start..]
}

/// Classifies failed git invocations. Matchers are tried in order; the first match wins.
///
/// The executor calls [`classify`](Self::classify) only when the exit code is not expected (or
/// the process died by a signal it did not send). Benign stderr (warnings, hints, progress, hook
/// chatter) never matches a matcher, so such failures are `GitFailed`.
#[derive(Debug, Clone)]
pub struct StderrClassifier {
    matchers: Vec<StderrMatcher>,
}

impl Default for StderrClassifier {
    fn default() -> Self {
        Self::new()
    }
}

impl StderrClassifier {
    /// The classifier with the default chain.
    pub fn new() -> Self {
        Self {
            matchers: default_stderr_matchers().to_vec(),
        }
    }

    /// A classifier with `matchers` instead of the default chain (prepend custom ones to
    /// [`default_stderr_matchers`] to extend it).
    pub fn with_matchers(matchers: Vec<StderrMatcher>) -> Self {
        Self { matchers }
    }

    /// The chain in evaluation order.
    pub fn matchers(&self) -> &[StderrMatcher] {
        &self.matchers
    }

    /// The first matcher accepting the input, if any.
    pub fn match_input(&self, input: &StderrInput<'_>) -> Option<&StderrMatcher> {
        let root = subcommand_root(&input.cmd.subcommand);
        self.matchers.iter().find(|m| m.accepts(input, root))
    }

    /// The error for a failed invocation: the matched code, or `GitFailed` (with the exit code
    /// or signal in the message). Details carry the exit code, signal, redacted argv, git
    /// version and the redacted stderr tail (at most 4 KB). Only the last 4 KB of `stdout` are
    /// examined.
    pub fn classify(
        &self,
        cmd: &GitCommand,
        exit_code: Option<i32>,
        signal: Option<&str>,
        stderr: &str,
        stdout: &str,
    ) -> AppError {
        let input = StderrInput {
            cmd,
            exit_code,
            signal,
            stderr,
            stdout: tail(stdout, STDERR_TAIL_MAX),
        };
        let matcher = if signal.is_none() {
            self.match_input(&input)
        } else {
            None
        };
        let mut error = match (matcher, signal) {
            (Some(m), _) => {
                let e = AppError::new(m.code, m.message.clone());
                match m.retryable {
                    Some(r) => e.retryable(r),
                    None => e,
                }
            }
            (None, None) => AppError::new(
                ErrorCode::GitFailed,
                Message::new(
                    "error.git.failed",
                    "git {subcommand} failed with exit code {exitCode}.",
                )
                .with_param("subcommand", cmd.subcommand.as_str())
                .with_param("exitCode", exit_code.unwrap_or(-1)),
            ),
            (None, Some(signal)) => AppError::new(
                ErrorCode::GitFailed,
                Message::new(
                    "error.git.killed",
                    "git {subcommand} was terminated by {signal}.",
                )
                .with_param("subcommand", cmd.subcommand.as_str())
                .with_param("signal", signal),
            ),
        };
        if let Some(code) = exit_code {
            error = error.with_exit_code(code);
        }
        if let Some(signal) = signal {
            error = error.with_detail("signal", signal);
        }
        error = error.with_command(&cmd.redacted_argv);
        if let Some(version) = &cmd.git_version {
            error = error.with_git_version(version);
        }
        error = error.with_stderr_tail(tail(stderr, STDERR_TAIL_MAX));
        if let Some(m) = matcher {
            error = error.with_detail("matcher", m.id.as_str());
            for (k, v) in &m.details {
                error = error.with_detail(k.as_str(), v.as_str());
            }
        }
        error
    }
}
