//! Port of `errors/stderr-classifier.test.ts`, `errors/stderr-patterns.test.ts` and
//! `errors/stderr.golden.test.ts` (the corpus is read in place from the TypeScript package).

use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;

use gitaverse_kernel::{
    CallOptions, DetailValue, ErrorCode, Message, MessageParam, STDERR_TAIL_MAX, Secret,
};
use serde::Deserialize;

use super::stderr_classifier::{
    StderrClassifier, StderrInput, StderrMatcher, default_stderr_matchers, js_regex,
};
use crate::command::{GIT_SUBCOMMANDS, GitCommand, GitCommandBuilder, is_git_subcommand};
use crate::exec::RunOptions;
use crate::test_support::{
    ExecOpts, FakeProcessSpawner, InstOpts, TestEx, fake_installation, fake_repo, make_executor,
    unwrap_err,
};

fn cmd(sub: &str) -> GitCommand {
    GitCommandBuilder::new(
        Some(&fake_repo("repo-1", false)),
        &fake_installation(InstOpts::default()),
    )
    .sub(sub)
    .build()
}

fn c() -> StderrClassifier {
    StderrClassifier::new()
}

fn text(e: &gitaverse_kernel::AppError, key: &str) -> Option<String> {
    e.details()
        .get(key)
        .and_then(DetailValue::as_str)
        .map(str::to_owned)
}

// ---- StderrClassifier ----

#[test]
fn not_fully_merged_is_recognised_with_and_without_the_period_of_old_git() {
    for stderr in [
        "error: The branch 'topic' is not fully merged.\n",
        "error: the branch 'topic' is not fully merged\nhint: If you are sure you want to delete it, run 'git branch -D topic'\n",
    ] {
        let e = c().classify(&cmd("branch"), Some(1), None, stderr, "");
        assert_eq!(e.code(), ErrorCode::PreconditionFailed, "{stderr}");
        assert_eq!(
            text(&e, "reason").as_deref(),
            Some("notFullyMerged"),
            "{stderr}"
        );
    }
}

#[test]
fn falls_through_to_git_failed_with_exit_code_and_redacted_details() {
    let e = c().classify(&cmd("log"), Some(2), None, "weird\n", "");
    assert_eq!(e.code(), ErrorCode::GitFailed);
    assert_eq!(e.message().key, "error.git.failed");
    assert_eq!(
        e.message().param("subcommand"),
        Some(&MessageParam::Text("log".to_owned()))
    );
    assert_eq!(
        e.message().param("exitCode"),
        Some(&MessageParam::Number(2))
    );
    assert_eq!(e.details().exit_code(), Some(2));
    assert_eq!(e.details().stderr_tail(), Some("weird\n"));
    assert_eq!(e.details().git_version(), Some("2.43.0"));
    assert!(e.details().get("matcher").is_none());
}

#[test]
fn a_signal_death_is_git_failed_naming_the_signal_whatever_stderr_says() {
    let e = c().classify(
        &cmd("status"),
        None,
        Some("SIGKILL"),
        "fatal: not a git repository",
        "",
    );
    assert_eq!(e.code(), ErrorCode::GitFailed);
    assert_eq!(e.message().key, "error.git.killed");
    assert_eq!(text(&e, "signal").as_deref(), Some("SIGKILL"));
    assert_eq!(e.details().exit_code(), None);
}

#[test]
fn keeps_only_the_last_4_kb_of_stderr_and_redacts_credentials() {
    let long = format!("{}\nfatal: not a git repository\n", "x".repeat(10_000));
    let e = c().classify(&cmd("status"), Some(128), None, &long, "");
    assert_eq!(e.code(), ErrorCode::NotARepository);
    assert!(e.details().stderr_tail().unwrap().len() <= STDERR_TAIL_MAX);
    let s = Secret::new("classifier-secret-123");
    let leaky = c().classify(
        &cmd("fetch"),
        Some(128),
        None,
        &format!(
            "fatal: unable to access 'https://u:pw@h/r/': x {}\n",
            s.expose()
        ),
        "",
    );
    let tail = leaky.details().stderr_tail().unwrap();
    assert!(!tail.contains("pw@"));
    assert!(!tail.contains(s.expose()));
}

#[test]
fn marks_network_failures_retryable_and_lock_failures_retryable_by_default() {
    assert!(
        c().classify(
            &cmd("fetch"),
            Some(128),
            None,
            "fatal: unable to access 'x': Could not resolve host: h",
            ""
        )
        .is_retryable()
    );
    assert!(
        c().classify(
            &cmd("status"),
            Some(128),
            None,
            "fatal: Unable to create '/r/.git/index.lock': File exists.",
            ""
        )
        .is_retryable()
    );
    assert!(
        !c().classify(
            &cmd("status"),
            Some(128),
            None,
            "fatal: not a git repository",
            ""
        )
        .is_retryable()
    );
}

#[test]
fn attaches_fixed_details_of_the_matcher_reason() {
    let e = c().classify(
        &cmd("push"),
        Some(128),
        None,
        "fatal: The current branch x has no upstream branch.\n",
        "",
    );
    assert_eq!(text(&e, "matcher").as_deref(), Some("noUpstream"));
    assert_eq!(text(&e, "reason").as_deref(), Some("noUpstream"));
}

#[test]
fn reads_stdout_only_for_the_matchers_and_subcommands_that_report_there() {
    let conflict = "CONFLICT (content): Merge conflict in f\n";
    assert_eq!(
        c().classify(&cmd("merge"), Some(1), None, "", conflict)
            .code(),
        ErrorCode::Conflict
    );
    // A log subject that looks like a merge report is not a conflict.
    assert_eq!(
        c().classify(&cmd("log"), Some(1), None, "", conflict)
            .code(),
        ErrorCode::GitFailed
    );
    assert_eq!(
        c().classify(
            &cmd("commit"),
            Some(1),
            None,
            "",
            "nothing to commit, working tree clean\n"
        )
        .code(),
        ErrorCode::NothingToCommit
    );
    assert_eq!(
        c().classify(&cmd("show"), Some(1), None, "", "nothing to commit\n")
            .code(),
        ErrorCode::GitFailed
    );
}

#[test]
fn matches_conflicts_reported_after_a_carriage_return_progress_line() {
    let e = c().classify(
        &cmd("rebase"),
        Some(1),
        None,
        "Rebasing (1/1)\rerror: could not apply abc1234... msg\n",
        "",
    );
    assert_eq!(e.code(), ErrorCode::Conflict);
}

#[test]
fn distinguishes_ref_cas_failures_from_ref_lock_contention() {
    assert_eq!(
        c().classify(
            &cmd("update-ref"),
            Some(128),
            None,
            "fatal: cannot lock ref 'refs/heads/x': is at 1111111 but expected 2222222",
            ""
        )
        .code(),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(
        c().classify(
            &cmd("update-ref"),
            Some(128),
            None,
            "fatal: cannot lock ref 'refs/heads/x': Unable to create '/r/.git/refs/heads/x.lock': File exists.",
            ""
        )
        .code(),
        ErrorCode::IndexLocked
    );
}

#[test]
fn distinguishes_ssh_authentication_from_local_permission_errors() {
    assert_eq!(
        c().classify(
            &cmd("fetch"),
            Some(128),
            None,
            "git@h: Permission denied (publickey).",
            ""
        )
        .code(),
        ErrorCode::AuthFailed
    );
    assert_eq!(
        c().classify(
            &cmd("add"),
            Some(128),
            None,
            "error: open(\"f\"): Permission denied\n",
            ""
        )
        .code(),
        ErrorCode::Io
    );
}

#[test]
fn custom_matchers_run_in_order_the_chain_can_be_extended() {
    let mut custom = StderrMatcher::new(
        "lfs",
        ErrorCode::Unsupported,
        Message::new("error.git.lfs", "Git LFS is missing."),
    );
    custom.stderr =
        vec![js_regex("git-lfs filter-process: git-lfs: command not found", false).unwrap()];
    let mut matchers = vec![custom];
    matchers.extend(default_stderr_matchers().iter().cloned());
    let chain = StderrClassifier::with_matchers(matchers);
    assert_eq!(chain.matchers()[0].id, "lfs");
    assert_eq!(
        chain
            .classify(
                &cmd("checkout"),
                Some(128),
                None,
                "git-lfs filter-process: git-lfs: command not found",
                ""
            )
            .code(),
        ErrorCode::Unsupported
    );
    assert_eq!(
        chain
            .classify(
                &cmd("status"),
                Some(128),
                None,
                "fatal: not a git repository",
                ""
            )
            .code(),
        ErrorCode::NotARepository
    );
}

#[test]
fn supports_predicate_only_matchers_subcommand_filters_and_retryable_overrides() {
    let mut exit5 = StderrMatcher::new("exit5", ErrorCode::Stale, Message::new("k", "f"));
    exit5.retryable = Some(false);
    exit5.subcommands = Some(vec!["fetch".to_owned()]);
    exit5.when = Some(Arc::new(|i: &StderrInput<'_>| i.exit_code == Some(5)));
    let never = StderrMatcher::new("never", ErrorCode::Internal, Message::new("k", "f"));
    let chain = StderrClassifier::with_matchers(vec![never, exit5.clone()]);
    let e = chain.classify(&cmd("fetch"), Some(5), None, "", "");
    assert_eq!(e.code(), ErrorCode::Stale);
    assert!(!e.is_retryable());
    assert_eq!(
        chain.classify(&cmd("push"), Some(5), None, "", "").code(),
        ErrorCode::GitFailed
    );
    assert_eq!(
        chain.classify(&cmd("fetch"), Some(4), None, "", "").code(),
        ErrorCode::GitFailed
    );
    let mut gated = exit5;
    gated.id = "gated".to_owned();
    gated.stderr = vec![js_regex("boom", false).unwrap()];
    gated.when = Some(Arc::new(|_: &StderrInput<'_>| false));
    assert_eq!(
        StderrClassifier::with_matchers(vec![gated])
            .classify(&cmd("fetch"), Some(5), None, "boom", "")
            .code(),
        ErrorCode::GitFailed
    );
}

#[test]
fn is_stable_for_repeated_classification() {
    // TypeScript: global regular expressions keep `lastIndex`; Rust regexes are stateless.
    let mut g = StderrMatcher::new("g", ErrorCode::Io, Message::new("k", "f"));
    g.stderr = vec![js_regex("disk", false).unwrap()];
    let chain = StderrClassifier::with_matchers(vec![g]);
    for _ in 0..3 {
        assert_eq!(
            chain
                .classify(&cmd("status"), Some(1), None, "the disk is full", "")
                .code(),
            ErrorCode::Io
        );
    }
}

#[test]
fn has_unique_matcher_ids_and_a_message_for_each() {
    let ids: Vec<&str> = default_stderr_matchers()
        .iter()
        .map(|m| m.id.as_str())
        .collect();
    let mut unique = ids.clone();
    unique.sort_unstable();
    unique.dedup();
    assert_eq!(unique.len(), ids.len());
    for m in default_stderr_matchers() {
        assert_eq!(m.message.key, format!("error.git.{}", m.id));
        assert!(m.stderr.len() + m.stdout.len() > 0);
    }
}

#[test]
fn reports_details_precisely_exit_code_signal_version_tail_boundary() {
    let exact = "y".repeat(STDERR_TAIL_MAX);
    assert_eq!(
        c().classify(&cmd("status"), Some(1), None, &exact, "")
            .details()
            .stderr_tail(),
        Some(exact.as_str())
    );
    let over = format!("z{exact}");
    assert_eq!(
        c().classify(&cmd("status"), Some(1), None, &over, "")
            .details()
            .stderr_tail(),
        Some(exact.as_str())
    );
    let weird = c().classify(&cmd("status"), None, None, "", "");
    assert_eq!(weird.code(), ErrorCode::GitFailed);
    assert_eq!(
        weird.message().params,
        [
            ("subcommand", MessageParam::Text("status".to_owned())),
            ("exitCode", MessageParam::Number(-1)),
        ]
    );
    assert_eq!(weird.details().exit_code(), None);
    assert!(weird.details().get("signal").is_none());
    let no_version = GitCommand {
        git_version: None,
        ..cmd("status")
    };
    assert!(
        c().classify(&no_version, Some(1), None, "", "")
            .details()
            .git_version()
            .is_none()
    );
    let killed = c().classify(&cmd("fetch"), None, Some("SIGTERM"), "", "");
    assert_eq!(
        killed.message(),
        &Message::new(
            "error.git.killed",
            "git {subcommand} was terminated by {signal}."
        )
        .with_param("subcommand", "fetch")
        .with_param("signal", "SIGTERM")
    );
    assert_eq!(
        c().classify(&cmd("log"), Some(3), None, "", "")
            .message()
            .fallback,
        "git {subcommand} failed with exit code {exitCode}."
    );
    // Without an override the code's default retryability applies.
    assert!(
        !c().classify(
            &cmd("status"),
            Some(128),
            None,
            "fatal: not a git repository",
            ""
        )
        .is_retryable()
    );
}

#[test]
fn every_default_matcher_has_a_translatable_message() {
    for m in default_stderr_matchers() {
        assert!(m.message.fallback.trim().len() > 10, "{}", m.id);
        assert!(m.message.fallback.ends_with('.'), "{}", m.id);
        assert!(!m.message.fallback.contains('{'), "{}", m.id);
    }
    let e = c().classify(
        &cmd("status"),
        Some(128),
        None,
        "fatal: not a git repository",
        "",
    );
    assert_eq!(
        e.message(),
        &Message::new(
            "error.git.notARepository",
            "This folder is not a git repository."
        )
    );
}

// ---- default matcher patterns ----

fn golden_root() -> PathBuf {
    gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), "errors")
}

/// Lines (from git and forges) for patterns the recorded corpus does not reach.
const SUPPLEMENTAL: &[&str] = &[
    "fatal: unsafe repository ('/srv/r' is owned by someone else)",
    "fatal: this operation must be run in a work tree",
    "fatal: cannot lock ref 'refs/heads/x': reference already exists",
    "fatal: cannot lock ref 'refs/heads/x': reference is missing but expected 1234567",
    "error: could not lock config file /r/.git/config: File exists",
    "fatal: Unable to create '/r/.git/shallow.lock' because File exists",
    "fatal: You have not concluded your cherry-pick (CHERRY_PICK_HEAD exists).",
    "fatal: It seems that there is already a rebase-apply directory, and",
    "error: revert is already in progress",
    "You are in the middle of an am session.",
    "fatal: You are in the middle of a merge -- cannot amend.",
    "fatal: There is no merge to abort (MERGE_HEAD missing).",
    "remote: error: GH006: Protected branch update failed for refs/heads/main.",
    "remote: GitLab: You are not allowed to force push code to a protected branch on this project.",
    " ! [remote rejected] main -> main (protected branch hook declined)",
    " ! [remote rejected] main -> main (pre-receive hook declined)\nerror: failed to push some refs to 'x'",
    "error: failed to push some refs to 'x'\nhint: the pre-receive hook declined",
    "error: failed to run pre-push hook",
    "error: could not run hook 'post-checkout'",
    " ! [rejected]        v1 -> v1 (already exists)",
    "Updates were rejected because the tip of your current branch is behind",
    "fatal: Authentication failed for 'https://h/r.git/'",
    "git@h: Permission denied (keyboard-interactive,publickey).",
    "fatal: could not read Password for 'https://u@h': terminal prompts disabled",
    "remote: HTTP Basic: Access denied",
    "fatal: unable to access 'https://h/': The requested URL returned error: 401",
    "error: Your local changes would be overwritten by cherry-pick.",
    "error: x.txt: already exists in working directory",
    "error: The following untracked working tree files would be removed by checkout:",
    "error: cannot pull with rebase: Your index contains uncommitted changes.",
    "error: Cannot pull with rebase: You have unstaged changes.",
    "CONFLICT (modify/delete): f.txt deleted in HEAD and modified in topic.",
    "error: Reverting is not possible because you have unmerged files.",
    "src/f.txt: needs merge",
    "error: src/main.c: patch does not apply",
    "error: branch 'feature/x' not found",
    "error: you need to resolve your current index first",
    "Automatic merge failed; fix conflicts and then commit the result.",
    "nothing to commit (create/copy files and use \"git add\" to track)",
    "nothing added to commit but untracked files present",
    "no changes added to commit (use \"git add\" and/or \"git commit -a\")",
    "No local changes to save",
    "fatal: You are not currently on a branch.",
    "fatal: HEAD does not point to a branch",
    "fatal: You are on a branch yet to be born",
    "fatal: The current branch topic has no upstream branch.",
    "error: Cannot delete branch 'topic' checked out at '/w'",
    "fatal: 'topic' is already checked out at '/w'",
    "fatal: refusing to fetch into branch 'refs/heads/main' checked out at '/w'",
    "fatal: 'wt' already exists",
    "error: remote origin already exists.",
    "error: the following files have changes staged in the index:",
    "error: the following file has staged content different from both the file and the HEAD:",
    "fatal: unable to auto-detect email address (got 'u@h.(none)')",
    "error: ssh failed to sign the data",
    "fatal: bad revision 'nope'",
    "fatal: invalid reference: nope",
    "fatal: invalid object name 'nope'.",
    "fatal: not a valid ref: refs/x",
    "fatal: unable to read tree 0123456789abcdef0123456789abcdef01234567",
    "error: stash@{9} is not a valid reference",
    "merge: nope - not something we can merge",
    "fatal: no such ref: refs/x",
    "fatal: abc: not a valid SHA1",
    "error: pathspec 'nope' did not match any file(s) known to git",
    "fatal: path 'docs/a.md' exists on disk, but not in 'HEAD'",
    "error: tag 'nope' not found.",
    "fatal: No such remote 'nope'",
    "error: abc is not a stash-like commit",
    "fatal: Path 'src/x.ts' does not exist (neither on disk nor in the index)",
    "fatal: no such path 'x' in HEAD",
    "fatal: 'a..b' is not a valid tag name.",
    "error: invalid key: nosection",
    "error: key does not contain a section: novalue",
    "fatal: option '--end-of-options' must come before non-option arguments",
    "usage: git branch [<options>]",
    "fatal: unknown value for config 'core.x': y",
    "ssh: connect to host h port 22: Connection refused",
    "read: Connection reset by peer",
    "fatal: unable to write new index file: Read-only file system",
    "error: unable to create file x: No such file or directory",
    "fatal: packed object 0123456789abcdef0123456789abcdef01234567 (stored in p.pack) is corrupt",
    "error: object file .git/objects/01/23 is empty",
    "fatal: index file smaller than expected",
    "fatal: x: Permission denied",
    "fatal: Out of memory, malloc failed (tried to allocate 1 bytes)",
    "error: x509 failed to sign the data",
    "There is no tracking information for the current branch.",
    "fatal: no upstream configured for branch 'main'",
    "hint: Diverging branches can't be fast-forwarded, you need to either:",
    " ! [rejected]        main -> main (non-fast-forward)",
    "Updates were rejected because the remote contains work that you do not",
    "Host key verification failed.",
    "fatal: Could not read from remote repository.",
    "Rebasing (1/2)\rerror: could not apply 1234567... msg",
    "Could not apply 1234567... msg",
    "error: The branch 'topic' is not fully merged.",
];

/// The corpus files (`*.txt`, sorted by name like Node's `readdirSync`) then the supplement.
fn samples() -> Vec<String> {
    let dir = golden_root().join("stderr");
    let mut names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| {
            std::path::Path::new(n)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("txt"))
        })
        .collect();
    names.sort();
    let mut out: Vec<String> = names
        .iter()
        .map(|n| fs::read_to_string(dir.join(n)).unwrap())
        .collect();
    out.extend(SUPPLEMENTAL.iter().map(|s| (*s).to_owned()));
    out
}

#[test]
fn every_default_pattern_matches_a_sample() {
    let samples = samples();
    let mut unmatched = Vec::new();
    for m in default_stderr_matchers() {
        for (kind, patterns) in [("stderr", &m.stderr), ("stdout", &m.stdout)] {
            for p in patterns {
                if !samples.iter().any(|s| p.is_match(s)) {
                    unmatched.push(format!("{} {kind} {}", m.id, p.as_str()));
                }
            }
        }
    }
    assert!(unmatched.is_empty(), "{unmatched:#?}");
}

fn is_js_terminator(c: char) -> bool {
    matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// JavaScript `text.replace(/^/gm, prefix)`: before every position that starts a line.
fn prefix_lines(text: &str, prefix: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut at_line_start = true;
    for c in text.chars() {
        if at_line_start {
            out.push_str(prefix);
        }
        out.push(c);
        at_line_start = is_js_terminator(c);
    }
    if at_line_start {
        out.push_str(prefix);
    }
    out
}

/// JavaScript `text.replace(/$/gm, suffix)`: before every line terminator and at the end.
fn suffix_lines(text: &str, suffix: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if is_js_terminator(c) {
            out.push_str(suffix);
        }
        out.push(c);
    }
    out.push_str(suffix);
    out
}

fn describe(
    classifier: &StderrClassifier,
    command: &GitCommand,
    stderr: &str,
    stdout: &str,
) -> String {
    let e = classifier.classify(command, Some(1), None, stderr, stdout);
    let reason = e
        .details()
        .get("reason")
        .and_then(DetailValue::as_str)
        .unwrap_or("-")
        .to_owned();
    [
        e.code().as_str().to_owned(),
        e.message().key.to_owned(),
        e.message().fallback.to_string(),
        reason,
    ]
    .join(" | ")
}

#[test]
fn classifies_samples_embedded_copies_and_suffixed_copies_as_recorded_near_miss_golden() {
    let classifier = StderrClassifier::new();
    let commit = cmd("commit");
    let mut map: BTreeMap<String, String> = BTreeMap::new();
    for (i, sample) in samples().iter().enumerate() {
        map.insert(
            format!("{i:03} plain"),
            describe(&classifier, &commit, sample, ""),
        );
        // The same text quoted by a hook or a remote ("hook: <line>") on every line.
        map.insert(
            format!("{i:03} embedded"),
            describe(&classifier, &commit, &prefix_lines(sample, "hook: "), ""),
        );
        // The same text with trailing noise on every line.
        map.insert(
            format!("{i:03} suffixed"),
            describe(&classifier, &commit, &suffix_lines(sample, " (noise)"), ""),
        );
        map.insert(
            format!("{i:03} stdout"),
            describe(&classifier, &commit, "", sample),
        );
    }
    for sub in GIT_SUBCOMMANDS {
        map.insert(
            format!("sub {sub}"),
            describe(
                &classifier,
                &cmd(sub),
                "",
                "CONFLICT (content): Merge conflict in f\nnothing to commit\n",
            ),
        );
    }
    // Only the stdout tail is examined.
    map.insert(
        "stdout tail".to_owned(),
        describe(
            &classifier,
            &commit,
            "",
            &format!("nothing to commit\n{}", "x".repeat(5000)),
        ),
    );
    let expected = gitaverse_test_support::golden::read_json(
        &golden_root()
            .join("git-2.43.0")
            .join("classification-map.expected.json"),
    );
    gitaverse_test_support::golden::assert_json_matches("classification-map", &map, &expected);
}

// ---- stderr corpus ----

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    subcommand: String,
    exit_code: i32,
    code: String,
}

#[derive(Debug, Deserialize)]
struct BenignCase {
    subcommand: String,
}

fn load<T: serde::de::DeserializeOwned>(dir: &str) -> BTreeMap<String, T> {
    let text = fs::read_to_string(golden_root().join(dir).join("expected.json")).unwrap();
    serde_json::from_str(&text).unwrap()
}

fn read(dir: &str, file: &str) -> String {
    fs::read_to_string(golden_root().join(dir).join(file)).unwrap_or_default()
}

fn cmd_for(sub: &str) -> GitCommand {
    assert!(is_git_subcommand(sub), "{sub}");
    cmd(sub)
}

#[test]
fn has_at_least_40_cases_each_with_an_input_file_and_no_orphan_files() {
    let cases: BTreeMap<String, Case> = load("stderr");
    assert!(cases.len() >= 40);
    let files: Vec<String> = fs::read_dir(golden_root().join("stderr"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|f| f != "expected.json")
        .collect();
    for f in &files {
        let base = f
            .strip_suffix(".stdout.txt")
            .or_else(|| f.strip_suffix(".txt"))
            .unwrap_or(f);
        assert!(cases.contains_key(base), "orphan golden file {f}");
    }
    for name in cases.keys() {
        assert!(files.contains(&format!("{name}.txt")), "{name}");
    }
}

#[test]
fn stderr_corpus_case_maps_to_its_error_code() {
    let cases: BTreeMap<String, Case> = load("stderr");
    let classifier = StderrClassifier::new();
    for (name, case) in &cases {
        let stderr = read("stderr", &format!("{name}.txt"));
        let stdout = read("stderr", &format!("{name}.stdout.txt"));
        let e = classifier.classify(
            &cmd_for(&case.subcommand),
            Some(case.exit_code),
            None,
            &stderr,
            &stdout,
        );
        assert_eq!(
            e.code().as_str(),
            case.code,
            "{name}: {:?}",
            e.details().get("matcher")
        );
        assert_eq!(e.details().exit_code(), Some(case.exit_code), "{name}");
        assert_eq!(e.details().git_version(), Some("2.43.0"), "{name}");
        assert_eq!(e.details().command().unwrap()[0], "git", "{name}");
        assert!(e.details().stderr_tail().is_some(), "{name}");
        assert!(!e.message().fallback.is_empty(), "{name}");
    }
}

#[test]
fn covers_every_matcher_of_the_default_chain() {
    let cases: BTreeMap<String, Case> = load("stderr");
    let classifier = StderrClassifier::new();
    let mut fired: Vec<String> = Vec::new();
    for (name, case) in &cases {
        let command = cmd_for(&case.subcommand);
        let stderr = read("stderr", &format!("{name}.txt"));
        let stdout = read("stderr", &format!("{name}.stdout.txt"));
        let input = StderrInput {
            cmd: &command,
            exit_code: Some(case.exit_code),
            signal: None,
            stderr: &stderr,
            stdout: &stdout,
        };
        if let Some(m) = classifier.match_input(&input) {
            fired.push(m.id.clone());
        }
    }
    let missing: Vec<&str> = default_stderr_matchers()
        .iter()
        .map(|m| m.id.as_str())
        .filter(|id| !fired.iter().any(|f| f == id))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}

#[test]
fn benign_stderr_has_a_non_trivial_set() {
    assert!(load::<BenignCase>("benign").len() >= 20);
}

#[test]
fn benign_case_maps_to_git_failed_on_a_non_zero_exit_no_false_positive() {
    let classifier = StderrClassifier::new();
    for (name, case) in load::<BenignCase>("benign") {
        let stderr = read("benign", &format!("{name}.txt"));
        for exit_code in [1, 128] {
            let e = classifier.classify(
                &cmd_for(&case.subcommand),
                Some(exit_code),
                None,
                &stderr,
                "",
            );
            assert_eq!(
                e.code(),
                ErrorCode::GitFailed,
                "{name} matched {:?}",
                e.details().get("matcher")
            );
        }
    }
}

#[test]
fn benign_case_stays_a_success_on_exit_0() {
    for (name, case) in load::<BenignCase>("benign") {
        let stderr = read("benign", &format!("{name}.txt"));
        let spawner = FakeProcessSpawner::new();
        spawner.on(&[]).stderr(&stderr).exit(0);
        let stack = make_executor(Arc::new(spawner.clone()), ExecOpts::default());
        let ex = TestEx::new();
        let command = cmd_for(&case.subcommand);
        let (exec, c1) = (stack.executor.clone(), command.clone());
        let out = ex
            .run(async move {
                exec.run(&c1, RunOptions::default(), &CallOptions::default())
                    .await
            })
            .unwrap();
        assert_eq!(out.stderr, stderr, "{name}");
        spawner.on(&[]).stderr(&stderr).exit(2);
        let exec = stack.executor.clone();
        let r = ex.run(async move {
            exec.run(&command, RunOptions::default(), &CallOptions::default())
                .await
        });
        assert_eq!(unwrap_err(r).code(), ErrorCode::GitFailed, "{name}");
    }
}
