//! Port of `command/builder.test.ts`, `command/git-command.test.ts`,
//! `command/allowlists.test.ts` and `command/builder.prop.test.ts`.

use std::collections::BTreeMap;
use std::time::Duration;

use gitaverse_domain::{RefName, Revspec};
use gitaverse_kernel::{AppError, ErrorCode, Message, MessageParam, Secret};
use gitaverse_ports::{Pathspec, PathspecMagic, Platform};
use proptest::prelude::*;

use super::builder::{DEFAULT_GIT_TIMEOUT, GitCommandBuilder, PATHSPEC_ARGV_BUDGET};
use super::config_keys::{
    ALLOWED_CONFIG_KEYS, PINNED_CONFIG, is_allowed_config_key, is_allowed_config_value,
};
use super::env::{
    EnvPolicy, INHERITED_ENV_ALLOWLIST, NEVER_INHERITED, PINNED_ENV, READ_ONLY_ENV, TRACE_ENV,
    filter_inherited_env, is_allowlisted_env_key, is_never_inherited, is_trace_env_key,
    is_valid_env_name, pinned_env_for,
};
use super::git_command::{CancelMode, GitCommand, contains_secret, redact_arg, validate_command};
use super::subcommands::{
    FAMILIES, GIT_SUBCOMMANDS, is_git_subcommand, subcommand_root, subcommand_tokens,
    supports_end_of_options, supports_pathspec_from_file, supports_progress,
};
use crate::test_support::{ARGV_PREFIX, InstOpts, dec, fake_installation, fake_repo, unwrap_err};

fn inst() -> crate::locate::GitInstallation {
    fake_installation(InstOpts::default())
}

fn b() -> GitCommandBuilder {
    GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst())
}

fn literal() -> Vec<String> {
    ARGV_PREFIX
        .iter()
        .map(|s| (*s).to_owned())
        .chain(std::iter::once("--literal-pathspecs".to_owned()))
        .collect()
}

fn args_of(prefix: &[String], rest: &[&str]) -> Vec<String> {
    prefix
        .iter()
        .cloned()
        .chain(rest.iter().map(|s| (*s).to_owned()))
        .collect()
}

fn rev(s: &str) -> Revspec {
    Revspec::parse(s).unwrap()
}

fn rejection(builder: &GitCommandBuilder) -> &'static str {
    let cmd = builder.build();
    let e = cmd.rejected.expect("expected a rejection");
    assert_eq!(e.code(), ErrorCode::InvalidArgument);
    e.message().key
}

fn ps(path: &str) -> Pathspec {
    Pathspec::new(path)
}

fn env_map(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

// ---- GitCommandBuilder argv ----

#[test]
fn always_starts_with_the_hardening_prefix_and_literal_pathspecs() {
    assert_eq!(
        b().sub("status").build().args,
        args_of(&literal(), &["status"])
    );
}

#[test]
fn flag_appends_options_after_the_subcommand_in_call_order() {
    let cmd = b().sub("status").flag("--porcelain=v2").flag("-z").build();
    assert_eq!(
        cmd.args,
        args_of(&literal(), &["status", "--porcelain=v2", "-z"])
    );
}

#[test]
fn opt_renders_long_options_as_name_value_and_short_ones_as_two_tokens() {
    let cmd = b()
        .sub("log")
        .opt("--format", "%H%x00")
        .opt("-n", "5")
        .build();
    assert_eq!(
        cmd.args,
        args_of(&literal(), &["log", "--format=%H%x00", "-n", "5"])
    );
}

#[test]
fn opt_binds_a_value_that_starts_with_dash_to_its_option() {
    let cmd = b().sub("log").opt("--grep", "-fix").build();
    assert_eq!(cmd.args.last().unwrap(), "--grep=-fix");
    assert!(cmd.rejected.is_none());
}

#[test]
fn config_inserts_allowlisted_c_overrides_before_the_subcommand() {
    let cmd = b()
        .sub("diff")
        .config("diff.renameLimit", "1000")
        .flag("-M")
        .build();
    assert_eq!(
        cmd.args,
        args_of(&literal(), &["-c", "diff.renameLimit=1000", "diff", "-M"])
    );
}

#[test]
fn rev_places_revisions_after_end_of_options() {
    let cmd = b()
        .sub("log")
        .rev(&rev("main~2"))
        .rev(&rev("^v1.0"))
        .build();
    assert_eq!(
        cmd.args,
        args_of(&literal(), &["log", "--end-of-options", "main~2", "^v1.0"])
    );
}

#[test]
fn ref_places_reference_names_after_end_of_options() {
    let cmd = b()
        .sub("update-ref")
        .ref_name(&RefName::parse("refs/heads/topic").unwrap())
        .rev(&rev("0123456789abcdef0123456789abcdef01234567"))
        .build();
    assert_eq!(
        cmd.args,
        args_of(
            &literal(),
            &[
                "update-ref",
                "--end-of-options",
                "refs/heads/topic",
                "0123456789abcdef0123456789abcdef01234567",
            ]
        )
    );
}

#[test]
fn options_added_after_revisions_still_precede_end_of_options() {
    let cmd = b()
        .sub("log")
        .rev(&rev("HEAD"))
        .flag("-z")
        .opt("--max-count", "3")
        .build();
    assert_eq!(
        cmd.args,
        args_of(
            &literal(),
            &["log", "-z", "--max-count=3", "--end-of-options", "HEAD"]
        )
    );
}

#[test]
fn arg_adds_positional_values_which_may_start_with_dash_after_the_marker() {
    let cmd = b().sub("config").flag("--get").arg("core.bare").build();
    assert_eq!(
        cmd.args,
        args_of(
            &literal(),
            &["config", "--get", "--end-of-options", "core.bare"]
        )
    );
    let dash = b().sub("worktree add").arg("-weird dir").build();
    assert_eq!(
        dash.args[dash.args.len() - 2..],
        ["--end-of-options", "-weird dir"]
    );
}

#[test]
fn pathspecs_always_follow_double_dash_literally_by_default() {
    let cmd = b()
        .sub("log")
        .rev(&rev("HEAD"))
        .pathspecs(&[ps("src/a b.ts"), ps("-starts-with-dash"), ps(":(glob)*")])
        .build();
    assert_eq!(
        cmd.args,
        args_of(
            &literal(),
            &[
                "log",
                "--end-of-options",
                "HEAD",
                "--",
                "src/a b.ts",
                "-starts-with-dash",
                ":(glob)*",
            ]
        )
    );
}

#[test]
fn pathspecs_with_magic_drop_literal_pathspecs_and_spell_every_magic_explicitly() {
    let cmd = b()
        .sub("ls-files")
        .pathspecs(&[
            Pathspec::with_magic("*.ts", PathspecMagic::Glob),
            Pathspec::with_magic("vendor", PathspecMagic::Exclude),
            ps("x"),
        ])
        .build();
    let prefix: Vec<String> = ARGV_PREFIX.iter().map(|s| (*s).to_owned()).collect();
    assert_eq!(
        cmd.args,
        args_of(
            &prefix,
            &[
                "ls-files",
                "--",
                ":(glob)*.ts",
                ":(exclude)vendor",
                ":(literal)x"
            ]
        )
    );
}

#[test]
fn pathspecs_with_explicit_literal_magic_keep_literal_mode() {
    let cmd = b()
        .sub("add")
        .pathspecs(&[Pathspec::with_magic("a", PathspecMagic::Literal)])
        .build();
    assert_eq!(cmd.args, args_of(&literal(), &["add", "--", "a"]));
}

#[test]
fn pathspecs_empty_emits_a_bare_double_dash_and_repeated_calls_append() {
    let cmd = b().sub("log").rev(&rev("main")).pathspecs(&[]).build();
    assert_eq!(cmd.args.last().unwrap(), "--");
    let cmd = b()
        .sub("add")
        .pathspecs(&[ps("a")])
        .pathspecs(&[ps("b")])
        .build();
    assert_eq!(cmd.args[cmd.args.len() - 3..], ["--", "a", "b"]);
}

#[test]
fn keeps_unicode_spaces_crlf_and_windows_looking_paths_verbatim() {
    let paths = [
        "dïr/ファイル.txt",
        "with space/x",
        "crlf\r\nname",
        "C:\\Users\\me\\file.txt",
    ];
    let specs: Vec<Pathspec> = paths.iter().map(|p| ps(p)).collect();
    let cmd = b().sub("add").pathspecs(&specs).build();
    assert!(cmd.rejected.is_none());
    assert_eq!(cmd.args[cmd.args.len() - paths.len()..], paths);
}

fn many() -> Vec<Pathspec> {
    (0..2000)
        .map(|i| ps(&format!("dir/file-{i:05}.txt")))
        .collect()
}

#[test]
fn moves_huge_pathspec_lists_to_stdin_for_commands_that_support_pathspec_from_file() {
    let many = many();
    let cmd = b().sub("add").pathspecs(&many).build();
    assert_eq!(
        cmd.args,
        args_of(
            &literal(),
            &["add", "--pathspec-from-file=-", "--pathspec-file-nul"]
        )
    );
    let stdin = dec(cmd.stdin.as_deref().unwrap());
    let sent: Vec<&str> = stdin.split('\0').collect();
    let expected: Vec<&str> = many.iter().map(|p| p.path.as_str()).collect();
    assert_eq!(sent, expected);
    assert!(many.iter().map(|p| p.path.len() + 1).sum::<usize>() > PATHSPEC_ARGV_BUDGET);
}

#[test]
fn keeps_huge_pathspec_lists_in_argv_when_the_command_cannot_read_them_from_stdin() {
    let many = many();
    let cmd = b().sub("log").pathspecs(&many).build();
    assert_eq!(
        cmd.args.iter().position(|a| a == "--"),
        Some(literal().len() + 1)
    );
    assert!(cmd.stdin.is_none());
    let with_stdin = b().sub("add").stdin("x").pathspecs(&many).build();
    assert!(with_stdin.args.iter().any(|a| a == "--"));
}

#[test]
fn family_subcommands_become_two_tokens() {
    assert_eq!(
        b().sub("stash push")
            .flag("--include-untracked")
            .build()
            .args,
        args_of(&literal(), &["stash", "push", "--include-untracked"])
    );
    let cmd = b()
        .sub("worktree list")
        .flag("--porcelain")
        .flag("-z")
        .build();
    assert_eq!(
        cmd.args[cmd.args.len() - 4..],
        ["worktree", "list", "--porcelain", "-z"]
    );
}

#[test]
fn omits_end_of_options_for_subcommands_that_misread_it() {
    let checkout = b().sub("checkout").rev(&rev("main")).build();
    assert_eq!(checkout.args, args_of(&literal(), &["checkout", "main"]));
    let reset = b().sub("reset").flag("--hard").rev(&rev("HEAD~1")).build();
    assert_eq!(
        reset.args,
        args_of(&literal(), &["reset", "--hard", "HEAD~1"])
    );
    let restore = b()
        .sub("restore")
        .opt("--source", "HEAD")
        .pathspecs(&[ps("f")])
        .build();
    assert_eq!(
        restore.args,
        args_of(&literal(), &["restore", "--source=HEAD", "--", "f"])
    );
    // archive treats "--" as a path once --end-of-options was seen; check-attr, var and the
    // submodule family reject the marker outright (git 2.43).
    let archive = b()
        .sub("archive")
        .rev(&rev("HEAD"))
        .pathspecs(&[ps("src")])
        .build();
    assert_eq!(
        archive.args,
        args_of(&literal(), &["archive", "HEAD", "--", "src"])
    );
    for sub in ["check-attr", "var", "submodule status", "update-index"] {
        let cmd = b().sub(sub).arg("x").build();
        assert!(cmd.rejected.is_none());
        assert!(!cmd.args.iter().any(|a| a == "--end-of-options"));
        assert_eq!(
            rejection(&b().sub(sub).arg("-x")),
            "error.gitCommand.argDash"
        );
    }
}

#[test]
fn progress_adds_progress_after_the_options_and_lifts_the_default_timeout() {
    let cmd = b().sub("gc").flag("--prune=now").progress().build();
    assert_eq!(
        cmd.args,
        args_of(&literal(), &["gc", "--prune=now", "--progress"])
    );
    assert_eq!(cmd.timeout, None);
    assert!(cmd.progress);
}

// ---- GitCommandBuilder environment ----

const INHERITED: &[(&str, &str)] = &[
    ("PATH", "/usr/bin"),
    ("HOME", "/home/u"),
    ("LANG", "de_DE.UTF-8"),
    ("SSH_AUTH_SOCK", "/tmp/agent"),
    ("https_proxy", "http://proxy:3128"),
    ("NO_PROXY", "localhost"),
    ("XDG_CONFIG_HOME", "/home/u/.config"),
    ("GIT_DIR", "/evil/.git"),
    ("GIT_WORK_TREE", "/evil"),
    ("GIT_INDEX_FILE", "/evil/index"),
    ("GIT_CONFIG_GLOBAL", "/evil/config"),
    ("GIT_CONFIG_PARAMETERS", "'core.pager'='evil'"),
    ("GIT_CONFIG_COUNT", "1"),
    ("GIT_TRACE", "1"),
    ("GIT_TRACE2_EVENT", "/tmp/t"),
    ("GIT_EXEC_PATH", "/evil/libexec"),
    ("GIT_ALTERNATE_OBJECT_DIRECTORIES", "/evil/objects"),
    ("GIT_NAMESPACE", "ns"),
    ("EDITOR", "vim"),
    ("SECRET_TOKEN", "abc"),
    ("NODE_OPTIONS", "--inspect"),
];

fn env_builder() -> GitCommandBuilder {
    let inst = fake_installation(InstOpts {
        env: Some(INHERITED),
        ..InstOpts::default()
    });
    GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
}

#[test]
fn is_the_allowlist_of_inherited_variables_plus_the_pinned_ones() {
    let cmd = env_builder().sub("status").build();
    assert_eq!(
        cmd.env,
        env_map(&[
            ("PATH", "/usr/bin"),
            ("HOME", "/home/u"),
            ("LANG", "de_DE.UTF-8"),
            ("SSH_AUTH_SOCK", "/tmp/agent"),
            ("https_proxy", "http://proxy:3128"),
            ("NO_PROXY", "localhost"),
            ("XDG_CONFIG_HOME", "/home/u/.config"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("LC_ALL", "C"),
            ("GIT_FLUSH", "1"),
        ])
    );
}

#[test]
fn never_inherits_repository_redirecting_git_variables() {
    let cmd = env_builder().sub("status").build();
    for k in cmd.env.keys() {
        for bad in [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_CONFIG",
            "GIT_TRACE",
            "GIT_EXEC_PATH",
            "GIT_ALTERNATE",
            "GIT_NAMESPACE",
        ] {
            assert!(!k.starts_with(bad), "{k}");
        }
    }
}

#[test]
fn read_only_adds_git_optional_locks_and_marks_the_command_kill_cancellable() {
    let cmd = env_builder().sub("status").read_only().build();
    assert_eq!(cmd.env["GIT_OPTIONAL_LOCKS"], "0");
    assert!(cmd.read_only);
    assert_eq!(cmd.cancellable, CancelMode::Kill);
    let write = env_builder().sub("commit").build();
    assert!(!write.env.contains_key("GIT_OPTIONAL_LOCKS"));
    assert_eq!(write.cancellable, CancelMode::QueuedOnly);
}

#[test]
fn explicit_extras_are_passed_even_when_they_are_never_inherited() {
    let cmd = b()
        .sub("add")
        .env(&[("GIT_INDEX_FILE", "/tmp/backup-index"), ("CUSTOM", "x")])
        .build();
    assert_eq!(cmd.env["GIT_INDEX_FILE"], "/tmp/backup-index");
    assert_eq!(cmd.env["CUSTOM"], "x");
    assert_eq!(cmd.extra_env_keys, ["GIT_INDEX_FILE", "CUSTOM"]);
    assert!(validate_command(&cmd).is_ok());
}

#[test]
fn matches_windows_variable_names_case_insensitively() {
    let win = fake_installation(InstOpts {
        platform: Platform::Win32,
        executable: "C:\\Program Files\\Git\\cmd\\git.exe",
        env: Some(&[
            ("Path", "C:\\Windows"),
            ("SYSTEMROOT", "C:\\Windows"),
            ("UserProfile", "C:\\Users\\me"),
            ("git_dir", "x"),
            ("ComSpec", "cmd"),
        ]),
        ..InstOpts::default()
    });
    let cmd = GitCommandBuilder::new(None, &win).sub("version").build();
    assert_eq!(cmd.env["Path"], "C:\\Windows");
    assert_eq!(cmd.env["SYSTEMROOT"], "C:\\Windows");
    assert_eq!(cmd.env["UserProfile"], "C:\\Users\\me");
    assert!(!cmd.env.contains_key("git_dir"));
    assert!(!cmd.env.contains_key("ComSpec"));
    assert_eq!(
        cmd.executable.to_string_lossy(),
        "C:\\Program Files\\Git\\cmd\\git.exe"
    );
    assert!(validate_command(&cmd).is_ok());
}

#[test]
fn on_windows_pinned_names_are_protected_and_extras_replace_inherited_spellings_case_insensitively()
{
    let win = fake_installation(InstOpts {
        platform: Platform::Win32,
        env: Some(&[("Path", "C:\\W"), ("Home", "C:\\U"), ("TEMP", "C:\\T")]),
        ..InstOpts::default()
    });
    let w = || GitCommandBuilder::new(None, &win).sub("version");
    assert_eq!(
        rejection(&w().env(&[("lc_all", "de")])),
        "error.gitCommand.envPinned"
    );
    assert_eq!(
        rejection(&w().env(&[("git_optional_locks", "1")])),
        "error.gitCommand.envPinned"
    );
    let cmd = w()
        .env(&[("PATH", "D:\\override"), ("temp", "D:\\T")])
        .build();
    assert_eq!(
        cmd.env,
        env_map(&[
            ("Home", "C:\\U"),
            ("PATH", "D:\\override"),
            ("temp", "D:\\T"),
            ("GIT_TERMINAL_PROMPT", "0"),
            ("LC_ALL", "C"),
            ("GIT_FLUSH", "1"),
        ])
    );
    assert!(validate_command(&cmd).is_ok());
    // On POSIX names are case-sensitive: lc_all is another variable and PATH stays inherited.
    let posix = b()
        .sub("log")
        .env(&[("lc_all", "de"), ("path", "/x")])
        .build();
    assert!(posix.rejected.is_none());
    assert_eq!(posix.env["lc_all"], "de");
    assert_eq!(posix.env["LC_ALL"], "C");
    assert_eq!(posix.env["path"], "/x");
    assert_eq!(posix.env["PATH"], "/usr/bin:/bin");
}

#[test]
fn drops_inherited_values_containing_nul() {
    let inst = fake_installation(InstOpts {
        env: Some(&[("PATH", "a\0b"), ("HOME", "/h")]),
        ..InstOpts::default()
    });
    let cmd = GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
        .sub("status")
        .build();
    assert!(!cmd.env.contains_key("PATH"));
    assert_eq!(cmd.env["HOME"], "/h");
}

// ---- GitCommandBuilder other fields ----

#[test]
fn defaults_cwd_to_the_worktree_the_git_dir_of_a_bare_repository_or_nothing() {
    assert_eq!(
        b().sub("status").build().cwd.unwrap().to_string_lossy(),
        "/repo"
    );
    let bare = GitCommandBuilder::new(Some(&fake_repo("repo-1", true)), &inst())
        .sub("log")
        .build();
    assert_eq!(bare.cwd.unwrap().to_string_lossy(), "/repo.git");
    assert!(
        GitCommandBuilder::new(None, &inst())
            .sub("version")
            .build()
            .cwd
            .is_none()
    );
    assert_eq!(
        b().sub("status")
            .cwd("/elsewhere")
            .build()
            .cwd
            .unwrap()
            .to_string_lossy(),
        "/elsewhere"
    );
}

#[test]
fn records_repo_id_executable_version_and_subcommand() {
    let cmd = b().sub("status").build();
    assert_eq!(cmd.executable.to_string_lossy(), "/usr/bin/git");
    assert_eq!(cmd.repo_id.as_deref(), Some("repo-1"));
    assert_eq!(cmd.git_version.as_deref(), Some("2.43.0"));
    assert_eq!(cmd.subcommand, "status");
    assert!(!cmd.interactive_stdin);
    assert!(
        GitCommandBuilder::new(None, &inst())
            .sub("version")
            .build()
            .repo_id
            .is_none()
    );
}

#[test]
fn has_a_default_timeout_overridable() {
    assert_eq!(b().sub("status").build().timeout, Some(DEFAULT_GIT_TIMEOUT));
    assert_eq!(
        b().sub("status")
            .timeout(Duration::from_millis(5))
            .build()
            .timeout,
        Some(Duration::from_millis(5))
    );
    assert_eq!(
        b().sub("gc")
            .progress()
            .timeout(Duration::from_millis(1000))
            .build()
            .timeout,
        Some(Duration::from_millis(1000))
    );
}

#[test]
fn expect_exit_replaces_the_default_0_deduplicated() {
    assert_eq!(b().sub("diff").build().expected_exit, [0]);
    assert_eq!(
        b().sub("diff")
            .expect_exit(&[0, 1, 1])
            .build()
            .expected_exit,
        [0, 1]
    );
}

#[test]
fn stdin_encodes_strings_and_secrets_as_utf8_and_copies_byte_arrays() {
    assert_eq!(
        dec(b()
            .sub("commit")
            .stdin("héllo\n")
            .build()
            .stdin
            .as_deref()
            .unwrap()),
        "héllo\n"
    );
    let s = Secret::new("hunter2-stdin-only");
    let cmd = b().sub("commit").stdin_secret(&s).build();
    assert_eq!(dec(cmd.stdin.as_deref().unwrap()), "hunter2-stdin-only");
    assert!(!cmd.args.join(" ").contains("hunter2"));
    let mut bytes = vec![1u8, 2, 3];
    let c2 = b().sub("hash-object").stdin(bytes.as_slice()).build();
    bytes[0] = 9;
    assert_eq!(c2.stdin.unwrap(), [1, 2, 3]);
}

#[test]
fn cancellable_and_interactive_stdin_override_the_defaults() {
    let cmd = b().sub("fetch").cancellable(CancelMode::Kill).build();
    assert_eq!(cmd.cancellable, CancelMode::Kill);
    let coop = b()
        .sub("status")
        .read_only()
        .cancellable(CancelMode::Cooperative)
        .build();
    assert_eq!(coop.cancellable, CancelMode::Cooperative);
    assert!(
        b().sub("cat-file")
            .flag("--batch-command")
            .interactive_stdin()
            .build()
            .interactive_stdin
    );
}

#[test]
fn redacted_argv_is_git_plus_the_argv() {
    let cmd = b().sub("status").build();
    let mut expected = vec!["git".to_owned()];
    expected.extend(cmd.args.iter().cloned());
    assert_eq!(cmd.redacted_argv, expected);
}

#[test]
fn is_immutable_extending_a_shared_builder_never_changes_it() {
    let base = b().sub("log");
    let one = base.flag("-z").build();
    let two = base.opt("--format", "%H").build();
    assert!(one.args.iter().any(|a| a == "-z"));
    assert!(!two.args.iter().any(|a| a == "-z"));
    assert_eq!(base.build().args, args_of(&literal(), &["log"]));
}

#[test]
fn try_build_returns_ok_for_a_valid_command_and_err_for_a_rejected_one() {
    assert!(b().sub("status").try_build().is_ok());
    assert_eq!(
        unwrap_err(b().try_build()).code(),
        ErrorCode::InvalidArgument
    );
}

// ---- GitCommandBuilder rejections ----

#[test]
fn requires_exactly_one_allowlisted_subcommand() {
    assert_eq!(rejection(&b()), "error.gitCommand.subcommandMissing");
    assert_eq!(
        rejection(&b().sub("status").sub("log")),
        "error.gitCommand.subcommandTwice"
    );
    // Run-time check for values outside the allowlist.
    for bad in [
        "daemon",
        "upload-pack",
        "stash frobnicate",
        "stash  push",
        "",
        "credential fill",
    ] {
        assert_eq!(rejection(&b().sub(bad)), "error.gitCommand.subcommand");
    }
}

#[test]
fn refuses_malformed_managed_and_dangerous_options() {
    let cases: &[(GitCommandBuilder, &str)] = &[
        (b().sub("log").flag("x"), "error.gitCommand.optionSyntax"),
        (b().sub("log").flag("-"), "error.gitCommand.optionSyntax"),
        (b().sub("log").flag("--"), "error.gitCommand.optionSyntax"),
        (
            b().sub("log").flag("--end-of-options"),
            "error.gitCommand.optionManaged",
        ),
        (
            b().sub("log").flag("--literal-pathspecs"),
            "error.gitCommand.optionManaged",
        ),
        (
            b().sub("add").flag("--pathspec-from-file=x"),
            "error.gitCommand.optionManaged",
        ),
        (
            b().sub("gc").flag("--progress"),
            "error.gitCommand.optionManaged",
        ),
        (
            b().sub("fetch").flag("--upload-pack=evil"),
            "error.gitCommand.optionDangerous",
        ),
        (
            b().sub("push").opt("--receive-pack", "x"),
            "error.gitCommand.optionDangerous",
        ),
        (
            b().sub("clone").opt("--config", "core.sshCommand=x"),
            "error.gitCommand.optionDangerous",
        ),
        (
            b().sub("clone").opt("--template", "/x"),
            "error.gitCommand.optionDangerous",
        ),
        (
            b().sub("log").flag("--git-dir=/x"),
            "error.gitCommand.optionDangerous",
        ),
        (
            b().sub("log").flag("-z\n"),
            "error.gitCommand.optionControl",
        ),
        (
            b().sub("log").opt("--format=", "x"),
            "error.gitCommand.optionName",
        ),
        (b().sub("log").opt("--grep", "a\0b"), "error.gitCommand.nul"),
    ];
    for (builder, key) in cases {
        assert_eq!(rejection(builder), *key);
    }
}

#[test]
fn refuses_per_subcommand_aliases_of_dangerous_options_whatever_the_call_order() {
    assert_eq!(
        rejection(
            &b().sub("clone")
                .opt("-c", "core.sshCommand=evil")
                .arg("https://h/r")
                .arg("d")
        ),
        "error.gitCommand.optionDangerous"
    );
    assert_eq!(
        rejection(&b().sub("clone").opt("-u", "/evil/upload-pack")),
        "error.gitCommand.optionDangerous"
    );
    assert_eq!(
        rejection(&b().sub("rebase").opt("-x", "evil")),
        "error.gitCommand.optionDangerous"
    );
    assert_eq!(
        rejection(&b().opt("-x", "evil").sub("rebase")),
        "error.gitCommand.optionDangerous"
    );
    assert_eq!(
        rejection(&b().sub("rebase").flag("-x=evil")),
        "error.gitCommand.optionDangerous"
    );
    // The same letters are fine where they do not run programs.
    assert!(
        b().sub("switch")
            .opt("-c", "topic")
            .build()
            .rejected
            .is_none()
    );
    assert!(
        b().sub("commit")
            .opt("-c", "HEAD")
            .build()
            .rejected
            .is_none()
    );
    assert!(b().sub("add").flag("-u").build().rejected.is_none());
    assert!(b().sub("rebase").flag("-i").build().rejected.is_none());
}

#[test]
fn refuses_secrets_and_credentials_anywhere_in_argv() {
    let s = Secret::new("s3cr3t-token-value");
    let sneaky = s.expose();
    assert_eq!(
        rejection(&b().sub("log").opt("--grep", sneaky)),
        "error.gitCommand.secretInArgv"
    );
    assert_eq!(
        rejection(&b().sub("log").flag(&format!("--grep={sneaky}"))),
        "error.gitCommand.secretInArgv"
    );
    assert_eq!(
        rejection(&b().sub("config").arg(sneaky)),
        "error.gitCommand.secretInArgv"
    );
    assert_eq!(
        rejection(&b().sub("log").rev(&rev(sneaky))),
        "error.gitCommand.secretInArgv"
    );
    assert_eq!(
        rejection(&b().sub("log").config("user.name", sneaky)),
        "error.gitCommand.secretInArgv"
    );
    assert_eq!(
        rejection(&b().sub("fetch").arg("https://user:pw@example.com/r.git")),
        "error.gitCommand.secretInArgv"
    );
    assert_eq!(
        rejection(&b().sub("log").env(&[("X", format!("token {sneaky}"))])),
        "error.gitCommand.secretInEnv"
    );
}

#[test]
fn refuses_c_keys_outside_the_allowlist_and_program_running_values() {
    for key in [
        "core.sshCommand",
        "core.pager",
        "core.editor",
        "diff.external",
        "core.hooksPath",
        "credential.helper",
        "core.quotepath",
    ] {
        assert_eq!(
            rejection(&b().sub("log").config(key, "x")),
            "error.gitCommand.configKey"
        );
    }
    assert_eq!(
        rejection(&b().sub("status").config("core.fsmonitor", "/tmp/hook.sh")),
        "error.gitCommand.configValue"
    );
    assert!(
        b().sub("status")
            .config("core.fsmonitor", "true")
            .build()
            .rejected
            .is_none()
    );
    assert_eq!(
        rejection(&b().sub("log").config("user.name", "a\nb")),
        "error.gitCommand.configControl"
    );
    // Keys are case-insensitive in git.
    assert!(
        b().sub("log")
            .config("DIFF.RENAMES", "true")
            .build()
            .rejected
            .is_none()
    );
}

#[test]
fn refuses_invalid_revisions_and_reference_names_at_run_time() {
    // `Revspec` and `RefName` make invalid values unrepresentable: their parsers reject them
    // with the keys the TypeScript builder reported.
    assert_eq!(
        Revspec::parse("-n").unwrap_err().message().key,
        "error.revspec.dash"
    );
    assert_eq!(
        Revspec::parse("").unwrap_err().message().key,
        "error.revspec.empty"
    );
    assert_eq!(
        Revspec::parse("a\nb").unwrap_err().message().key,
        "error.revspec.control"
    );
    assert!(RefName::parse("-x").is_err());
    assert!(RefName::parse("refs/heads/a..b").is_err());
}

#[test]
fn refuses_empty_or_dash_led_positional_values_where_the_marker_is_unavailable() {
    assert_eq!(
        rejection(&b().sub("config").arg("")),
        "error.gitCommand.argEmpty"
    );
    assert_eq!(
        rejection(&b().sub("checkout").arg("-b")),
        "error.gitCommand.argDash"
    );
    assert_eq!(
        rejection(&b().sub("stash push").arg("--all")),
        "error.gitCommand.argDash"
    );
}

#[test]
fn refuses_bad_pathspecs() {
    assert_eq!(
        rejection(&b().sub("add").pathspecs(&[ps("")])),
        "error.gitCommand.pathspecEmpty"
    );
    assert_eq!(
        rejection(&b().sub("add").pathspecs(&[ps("a\0b")])),
        "error.gitCommand.nul"
    );
}

#[test]
fn refuses_invalid_env_cwd_timeout_exit_codes_and_modes() {
    let cases: &[(GitCommandBuilder, &str)] = &[
        (b().sub("log").env(&[("", "x")]), "error.gitCommand.envName"),
        (
            b().sub("log").env(&[("A=B", "x")]),
            "error.gitCommand.envName",
        ),
        (
            b().sub("log").env(&[("A", "x\0")]),
            "error.gitCommand.envValue",
        ),
        (
            b().sub("log").env(&[("LC_ALL", "de_DE")]),
            "error.gitCommand.envPinned",
        ),
        (
            b().sub("log").env(&[("GIT_OPTIONAL_LOCKS", "1")]),
            "error.gitCommand.envPinned",
        ),
        (b().sub("log").cwd(""), "error.gitCommand.cwd"),
        (b().sub("log").cwd("a\0"), "error.gitCommand.cwd"),
        (
            b().sub("log").timeout(Duration::ZERO),
            "error.gitCommand.timeout",
        ),
        (
            b().sub("log").expect_exit(&[]),
            "error.gitCommand.expectExit",
        ),
        (
            b().sub("log").expect_exit(&[256]),
            "error.gitCommand.expectExit",
        ),
        (b().sub("status").progress(), "error.gitCommand.progress"),
        (
            b().sub("cat-file").interactive_stdin().stdin("x"),
            "error.gitCommand.stdinTwice",
        ),
    ];
    for (builder, key) in cases {
        assert_eq!(rejection(builder), *key);
    }
}

#[test]
fn keeps_the_first_problem() {
    let cmd = b().sub("log").flag("--").config("core.pager", "x").build();
    assert_eq!(
        cmd.rejected.unwrap().message().key,
        "error.gitCommand.optionSyntax"
    );
}

// ---- validateCommand (run-time re-validation) ----

fn valid() -> GitCommand {
    b().sub("status").read_only().build()
}

fn validate_key(cmd: &GitCommand) -> &'static str {
    unwrap_err(validate_command(cmd)).message().key
}

#[test]
fn accepts_what_the_builder_produced() {
    assert!(validate_command(&valid()).is_ok());
}

#[test]
fn returns_the_builder_rejection() {
    let rejected = AppError::new(ErrorCode::InvalidArgument, Message::new("k", "f"));
    let cmd = GitCommand {
        rejected: Some(rejected),
        ..valid()
    };
    assert_eq!(validate_key(&cmd), "k");
}

#[test]
fn refuses_subcommands_outside_the_allowlist_or_missing_from_argv() {
    let cmd = GitCommand {
        subcommand: "daemon".to_owned(),
        ..valid()
    };
    assert_eq!(validate_key(&cmd), "error.gitCommand.subcommand");
    let v = valid();
    let cmd = GitCommand {
        args: v.args.iter().filter(|a| *a != "status").cloned().collect(),
        ..v
    };
    assert_eq!(validate_key(&cmd), "error.gitCommand.subcommandMissing");
}

#[test]
fn refuses_per_subcommand_aliases_of_dangerous_options_placed_after_the_subcommand() {
    let clone = GitCommandBuilder::new(None, &inst())
        .sub("clone")
        .arg("https://h/r.git")
        .arg("d")
        .build();
    assert!(validate_command(&clone).is_ok());
    let at = clone.args.iter().position(|a| a == "clone").unwrap() + 1;
    let mut args = clone.args.clone();
    args.splice(at..at, ["-c".to_owned(), "core.sshCommand=evil".to_owned()]);
    let tampered = GitCommand {
        args,
        ..clone.clone()
    };
    assert_eq!(validate_key(&tampered), "error.gitCommand.optionDangerous");
    // After the positional marker "-c" is data; for other subcommands the letter is harmless.
    let mut args = clone.args.clone();
    args.push("-c".to_owned());
    assert!(validate_command(&GitCommand { args, ..clone }).is_ok());
    let sw = b().sub("switch").opt("-c", "topic").build();
    assert!(validate_command(&sw).is_ok());
}

fn with_args(args: &[&str]) -> GitCommand {
    GitCommand {
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        ..valid()
    }
}

#[test]
fn refuses_c_keys_outside_the_allowlist_and_unknown_global_options() {
    assert_eq!(
        validate_key(&with_args(&[
            "--no-pager",
            "-c",
            "core.sshCommand=evil",
            "status"
        ])),
        "error.gitCommand.configKey"
    );
    let e = unwrap_err(validate_command(&with_args(&[
        "--no-pager",
        "-c",
        "novalue",
        "status",
    ])));
    assert_eq!(
        e.message().params,
        [("key", MessageParam::Text("novalue".to_owned()))]
    );
    assert_eq!(
        validate_key(&with_args(&["--git-dir=/evil", "status"])),
        "error.gitCommand.globalOption"
    );
    assert!(
        validate_command(&with_args(&[
            "--no-pager",
            "-c",
            "diff.renames=true",
            "-c",
            "color.ui=never",
            "status",
        ]))
        .is_ok()
    );
}

#[test]
fn refuses_nul_and_secrets_in_argv() {
    let v = valid();
    let mut args = v.args.clone();
    args.push("a\0".to_owned());
    assert_eq!(
        validate_key(&GitCommand { args, ..v.clone() }),
        "error.gitCommand.nul"
    );
    let s = Secret::new("tamper-secret-value");
    let mut args = v.args.clone();
    args.push(s.expose().to_owned());
    assert_eq!(
        validate_key(&GitCommand { args, ..v }),
        "error.gitCommand.secretInArgv"
    );
}

#[test]
fn refuses_inherited_git_redirections_and_unknown_variables_allows_declared_extras() {
    for k in [
        "GIT_DIR",
        "GIT_WORK_TREE",
        "GIT_INDEX_FILE",
        "GIT_CONFIG_GLOBAL",
        "GIT_TRACE2",
        "EDITOR",
    ] {
        let v = valid();
        let mut env = v.env.clone();
        env.insert(k.to_owned(), "x".to_owned());
        assert_eq!(
            validate_key(&GitCommand { env, ..v }),
            "error.gitCommand.envKey"
        );
    }
    let v = valid();
    let mut env = v.env.clone();
    env.insert("GIT_INDEX_FILE".to_owned(), "/x".to_owned());
    assert!(
        validate_command(&GitCommand {
            env,
            extra_env_keys: vec!["GIT_INDEX_FILE".to_owned()],
            ..v.clone()
        })
        .is_ok()
    );
    let s = Secret::new("env-secret-value");
    let mut env = v.env.clone();
    env.insert("X".to_owned(), s.expose().to_owned());
    assert_eq!(
        validate_key(&GitCommand {
            env,
            extra_env_keys: vec!["X".to_owned()],
            ..v.clone()
        }),
        "error.gitCommand.secretInEnv"
    );
    let mut env = v.env.clone();
    env.insert("A=B".to_owned(), "x".to_owned());
    assert_eq!(
        validate_key(&GitCommand { env, ..v.clone() }),
        "error.gitCommand.envSyntax"
    );
    let mut env = v.env.clone();
    env.insert("A".to_owned(), "x\0".to_owned());
    assert_eq!(
        validate_key(&GitCommand { env, ..v.clone() }),
        "error.gitCommand.envSyntax"
    );
    // Windows spellings of allowlisted names are accepted.
    assert!(
        validate_command(&GitCommand {
            env: env_map(&[("Path", "C:\\x"), ("SYSTEMROOT", "C:\\Windows")]),
            ..v
        })
        .is_ok()
    );
}

// ---- subcommand allowlist ----

#[test]
fn accepts_roots_and_family_actions_nothing_else() {
    for s in GIT_SUBCOMMANDS {
        assert!(is_git_subcommand(s));
    }
    for s in [
        "stash push",
        "worktree add",
        "submodule update",
        "commit-graph write",
        "maintenance run",
        "notes list",
        "remote add",
        "sparse-checkout set",
    ] {
        assert!(is_git_subcommand(s), "{s}");
    }
    for s in [
        "daemon",
        "upload-pack",
        "receive-pack",
        "filter-branch",
        "stash nope",
        "status x",
        "stash push x",
        "Status",
        " status",
        "help",
    ] {
        assert!(!is_git_subcommand(s), "{s}");
    }
}

#[test]
fn splits_tokens_and_roots() {
    assert_eq!(subcommand_tokens("stash push"), ["stash", "push"]);
    assert_eq!(subcommand_root("worktree add"), "worktree");
    assert_eq!(subcommand_root("log"), "log");
}

#[test]
fn knows_end_of_options_progress_and_pathspec_from_file_support() {
    assert!(supports_end_of_options("log"));
    assert!(!supports_end_of_options("checkout"));
    assert!(!supports_end_of_options("stash push"));
    assert!(supports_end_of_options("stash apply"));
    assert!(!supports_end_of_options("stash store"));
    assert!(!supports_end_of_options("archive"));
    assert!(!supports_end_of_options("submodule status"));
    assert!(supports_end_of_options("worktree add"));
    assert!(supports_progress("fetch"));
    assert!(!supports_progress("commit"));
    assert!(supports_pathspec_from_file("add"));
    assert!(!supports_pathspec_from_file("log"));
}

// ---- config allowlist ----

#[test]
fn contains_no_program_running_key() {
    let lower: Vec<String> = ALLOWED_CONFIG_KEYS
        .iter()
        .map(|k| k.to_lowercase())
        .collect();
    for k in [
        "core.sshcommand",
        "core.pager",
        "core.editor",
        "core.hookspath",
        "diff.external",
        "credential.helper",
        "gpg.program",
        "core.gitproxy",
        "core.askpass",
    ] {
        assert!(!lower.iter().any(|l| l == k), "{k}");
    }
    assert!(
        !lower
            .iter()
            .any(|k| k.starts_with("filter.") || k.ends_with(".textconv"))
    );
}

#[test]
fn is_case_insensitive_and_restricts_core_fsmonitor_to_booleans() {
    assert!(is_allowed_config_key("Diff.Renames"));
    assert!(!is_allowed_config_key("core.pager"));
    assert!(is_allowed_config_value("core.fsmonitor", "TRUE"));
    assert!(!is_allowed_config_value("core.fsmonitor", ".git/hooks/x"));
    assert!(is_allowed_config_value("user.name", "anything at all"));
}

#[test]
fn allows_follow_remote_head_for_any_remote_name_and_nothing_else_per_remote() {
    assert!(is_allowed_config_key("remote.origin.followRemoteHEAD"));
    assert!(is_allowed_config_key("REMOTE.my.fork.followremotehead"));
    assert!(!is_allowed_config_key("remote..followRemoteHEAD"));
    assert!(!is_allowed_config_key("remote.a=b.followRemoteHEAD"));
    assert!(!is_allowed_config_key("remote.origin.url"));
    assert!(!is_allowed_config_key("remote.origin.uploadpack"));
    assert!(!is_allowed_config_key("remote.origin.receivepack"));
    assert!(!is_allowed_config_key("remote.followRemoteHEAD"));
}

// ---- environment helpers ----

const NO_TRACE: EnvPolicy = EnvPolicy {
    inherit_trace: false,
};
const TRACE: EnvPolicy = EnvPolicy {
    inherit_trace: true,
};

fn allowlisted(name: &str) -> bool {
    is_allowlisted_env_key(name, Platform::Linux, NO_TRACE)
}

#[test]
fn allowlist_proxies_and_never_inherited_names() {
    assert!(allowlisted("PATH"));
    assert!(!allowlisted("Path"));
    assert!(is_allowlisted_env_key("Path", Platform::Win32, NO_TRACE));
    assert!(allowlisted("HTTPS_PROXY"));
    assert!(allowlisted("all_proxy"));
    assert!(!allowlisted("my_proxy"));
    assert!(!allowlisted("GIT_DIR"));
    assert!(is_never_inherited("GIT_CONFIG_NOSYSTEM", Platform::Linux));
    assert!(is_never_inherited("git_trace", Platform::Win32));
    assert!(!is_never_inherited("git_trace", Platform::Linux));
    assert!(!is_never_inherited("GIT_SSH_COMMAND", Platform::Linux));
    assert!(allowlisted("GIT_SSH_COMMAND"));
}

#[test]
fn passes_the_signing_ssh_askpass_display_and_tls_variables() {
    for k in [
        "GNUPGHOME",
        "GIT_SSH",
        "GIT_SSH_COMMAND",
        "GIT_SSH_VARIANT",
        "SSH_AUTH_SOCK",
        "SSH_ASKPASS",
        "GIT_ASKPASS",
        "DISPLAY",
        "WAYLAND_DISPLAY",
        "XDG_RUNTIME_DIR",
        "GIT_SSL_CAINFO",
        "SSL_CERT_FILE",
        "NO_PROXY",
        "no_proxy",
        "HTTPS_PROXY",
    ] {
        assert!(allowlisted(k), "{k}");
    }
    assert!(!allowlisted("gnupghome"));
    assert!(is_allowlisted_env_key(
        "gnupghome",
        Platform::Win32,
        NO_TRACE
    ));
    for k in [
        "GIT_SSL_NO_VERIFY",
        "GIT_PROXY_COMMAND",
        "GIT_EDITOR",
        "GITHUB_TOKEN",
    ] {
        assert!(!allowlisted(k), "{k}");
    }
}

#[test]
fn git_trace_is_inherited_only_with_the_opt_in_and_never_git_trace_redact() {
    let vars = env_map(&[
        ("GIT_TRACE", "/tmp/t"),
        ("GIT_TRACE2_EVENT", "/tmp/e"),
        ("GIT_TRACE_CURL", "1"),
        ("GIT_TRACE_REDACT", "0"),
        ("PATH", "/bin"),
    ]);
    assert_eq!(
        filter_inherited_env(&vars, Platform::Linux, NO_TRACE),
        env_map(&[("PATH", "/bin")])
    );
    assert_eq!(
        filter_inherited_env(&vars, Platform::Linux, TRACE),
        env_map(&[
            ("GIT_TRACE", "/tmp/t"),
            ("GIT_TRACE2_EVENT", "/tmp/e"),
            ("GIT_TRACE_CURL", "1"),
            ("PATH", "/bin"),
        ])
    );
    assert_eq!(
        filter_inherited_env(
            &env_map(&[("git_trace_redact", "0"), ("git_trace", "1")]),
            Platform::Win32,
            TRACE
        ),
        env_map(&[("git_trace", "1")])
    );
    assert!(is_trace_env_key("GIT_TRACE_PACKET", Platform::Linux));
    assert!(is_trace_env_key("GIT_TRACER", Platform::Linux));
    assert!(!is_trace_env_key("XGIT_TRACE", Platform::Linux));
    // The opt-in never opens the other never-inherited names.
    assert!(!is_allowlisted_env_key("GIT_DIR", Platform::Linux, TRACE));
    assert!(!is_allowlisted_env_key(
        "GIT_CONFIG_GLOBAL",
        Platform::Linux,
        TRACE
    ));
}

fn pairs(list: &[(&str, &str)]) -> BTreeMap<String, String> {
    env_map(list)
}

#[test]
fn pinned_env_for_combines_hardening_read_only_and_trace_variables() {
    assert_eq!(pinned_env_for(false, NO_TRACE), pairs(&PINNED_ENV));
    let mut read_only = pairs(&PINNED_ENV);
    read_only.insert("GIT_OPTIONAL_LOCKS".to_owned(), "0".to_owned());
    assert_eq!(pinned_env_for(true, NO_TRACE), read_only);
    let mut traced = pairs(&PINNED_ENV);
    traced.insert("GIT_TRACE_REDACT".to_owned(), "1".to_owned());
    assert_eq!(pinned_env_for(false, TRACE), traced);
}

#[test]
fn filter_inherited_env_keeps_spelling() {
    let out = filter_inherited_env(
        &env_map(&[("Path", "x"), ("HOME", "h"), ("FOO", "f")]),
        Platform::Win32,
        NO_TRACE,
    );
    assert_eq!(out, env_map(&[("Path", "x"), ("HOME", "h")]));
    assert!(filter_inherited_env(&BTreeMap::new(), Platform::Linux, NO_TRACE).is_empty());
}

#[test]
fn validates_env_names() {
    assert!(is_valid_env_name("A_B"));
    assert!(!is_valid_env_name(""));
    assert!(!is_valid_env_name("A=B"));
    assert!(!is_valid_env_name("A\0"));
}

// ---- secret helpers ----

#[test]
fn detects_registered_secrets_and_url_credentials() {
    let s = Secret::new("helper-secret-xyz");
    assert!(contains_secret(&format!("--x={}", s.expose())));
    assert!(contains_secret("https://u:p@host/r.git"));
    assert!(!contains_secret("plain text"));
    assert_eq!(redact_arg(&format!("a {}", s.expose())), "a [REDACTED]");
}

// ---- environment of built commands (ADR-0002 amendment 2026-10-21) ----

const AMENDMENT_INHERITED: &[(&str, &str)] = &[
    ("PATH", "/usr/bin"),
    ("HOME", "/home/u"),
    ("GNUPGHOME", "/home/u/.gnupg-work"),
    ("GIT_SSH_COMMAND", "ssh -o IdentitiesOnly=yes"),
    ("GIT_ASKPASS", "/usr/lib/ssh/x11-ssh-askpass"),
    ("GIT_TRACE", "/tmp/trace.log"),
    ("GIT_TRACE_REDACT", "0"),
    ("LC_ALL", "de_DE.UTF-8"),
    ("GIT_TERMINAL_PROMPT", "1"),
    ("SECRET_TOKEN", "fake-token-not-real"),
];

fn build_amended(trace: bool, extra: &[(&str, &str)]) -> GitCommand {
    let policy = EnvPolicy {
        inherit_trace: trace,
    };
    let mut inst = fake_installation(InstOpts::default());
    inst.env = filter_inherited_env(&env_map(AMENDMENT_INHERITED), Platform::Linux, policy);
    inst.env_policy = policy;
    GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
        .sub("fetch")
        .env(extra)
        .build()
}

#[test]
fn passes_signing_and_ssh_variables_forces_the_pinned_ones_drops_the_rest() {
    let cmd = build_amended(false, &[]);
    assert!(cmd.rejected.is_none());
    let mut expected = env_map(&[
        ("PATH", "/usr/bin"),
        ("HOME", "/home/u"),
        ("GNUPGHOME", "/home/u/.gnupg-work"),
        ("GIT_SSH_COMMAND", "ssh -o IdentitiesOnly=yes"),
        ("GIT_ASKPASS", "/usr/lib/ssh/x11-ssh-askpass"),
    ]);
    expected.extend(pairs(&PINNED_ENV));
    assert_eq!(cmd.env, expected);
    assert!(!cmd.inherit_trace);
    assert!(validate_command(&cmd).is_ok());
}

#[test]
fn an_explicit_askpass_extra_replaces_the_inherited_one() {
    let cmd = build_amended(false, &[("GIT_ASKPASS", "/opt/gitaverse/askpass")]);
    assert_eq!(cmd.env["GIT_ASKPASS"], "/opt/gitaverse/askpass");
    assert!(validate_command(&cmd).is_ok());
}

#[test]
fn with_the_trace_opt_in_git_trace_is_inherited_and_git_trace_redact_1_is_pinned() {
    let cmd = build_amended(true, &[]);
    assert_eq!(cmd.env["GIT_TRACE"], "/tmp/trace.log");
    assert_eq!(cmd.env["GIT_TRACE_REDACT"], "1");
    assert!(cmd.inherit_trace);
    assert!(validate_command(&cmd).is_ok());
    assert_eq!(
        build_amended(true, &[("GIT_TRACE_REDACT", "0")])
            .rejected
            .unwrap()
            .message()
            .key,
        "error.gitCommand.envPinned"
    );
    assert_eq!(
        build_amended(false, &[("GIT_TRACE_REDACT", "0")])
            .rejected
            .unwrap()
            .message()
            .key,
        "error.gitCommand.envPinned"
    );
}

#[test]
fn validate_command_refuses_trace_variables_without_the_opt_in_and_unredacted_traces() {
    let plain = build_amended(false, &[]);
    let traced = build_amended(true, &[]);
    let mut env = plain.env.clone();
    env.insert("GIT_TRACE_CURL".to_owned(), "1".to_owned());
    assert_eq!(
        validate_key(&GitCommand {
            env,
            ..plain.clone()
        }),
        "error.gitCommand.envKey"
    );
    let mut env = traced.env.clone();
    env.insert("GIT_TRACE_REDACT".to_owned(), "0".to_owned());
    assert_eq!(
        validate_key(&GitCommand { env, ..traced }),
        "error.gitCommand.traceRedact"
    );
    let mut env = plain.env.clone();
    env.insert("SECRET_TOKEN".to_owned(), "fake-token-not-real".to_owned());
    assert_eq!(
        validate_key(&GitCommand { env, ..plain }),
        "error.gitCommand.envKey"
    );
}

// ---- allowlists (pinned for review) ----

#[test]
fn subcommand_roots() {
    assert_eq!(
        GIT_SUBCOMMANDS,
        [
            "add",
            "apply",
            "archive",
            "blame",
            "branch",
            "cat-file",
            "check-attr",
            "check-ignore",
            "check-ref-format",
            "checkout",
            "cherry-pick",
            "clean",
            "clone",
            "commit",
            "commit-graph",
            "commit-tree",
            "config",
            "count-objects",
            "describe",
            "diff",
            "diff-files",
            "diff-index",
            "diff-tree",
            "fetch",
            "for-each-ref",
            "format-patch",
            "fsck",
            "gc",
            "hash-object",
            "init",
            "interpret-trailers",
            "log",
            "ls-files",
            "ls-remote",
            "ls-tree",
            "maintenance",
            "merge",
            "merge-base",
            "merge-tree",
            "mktag",
            "mktree",
            "mv",
            "name-rev",
            "notes",
            "pack-refs",
            "prune",
            "pull",
            "push",
            "read-tree",
            "rebase",
            "reflog",
            "remote",
            "repack",
            "reset",
            "restore",
            "rev-list",
            "rev-parse",
            "revert",
            "rm",
            "shortlog",
            "show",
            "show-ref",
            "sparse-checkout",
            "stash",
            "status",
            "submodule",
            "switch",
            "symbolic-ref",
            "tag",
            "update-index",
            "update-ref",
            "var",
            "verify-commit",
            "verify-tag",
            "version",
            "worktree",
            "write-tree",
        ]
    );
}

#[test]
fn family_actions() {
    let families: &[(&str, &[&str])] = &[
        (
            "stash",
            &[
                "push", "list", "show", "apply", "pop", "drop", "store", "create", "branch",
                "clear",
            ],
        ),
        (
            "worktree",
            &[
                "add", "list", "lock", "unlock", "move", "remove", "prune", "repair",
            ],
        ),
        (
            "submodule",
            &[
                "add",
                "status",
                "init",
                "deinit",
                "update",
                "sync",
                "set-branch",
                "set-url",
                "absorbgitdirs",
            ],
        ),
        ("commit-graph", &["write", "verify"]),
        ("maintenance", &["run"]),
        ("notes", &["list", "show", "add", "remove"]),
        (
            "remote",
            &[
                "add", "remove", "rename", "set-url", "get-url", "show", "prune",
            ],
        ),
        (
            "sparse-checkout",
            &["list", "init", "set", "add", "disable", "reapply"],
        ),
    ];
    assert_eq!(FAMILIES, families);
    let mut every_action: Vec<&str> = families
        .iter()
        .flat_map(|(_, a)| a.iter().copied())
        .collect();
    every_action.extend(["foreach", "frobnicate", ""]);
    for root in GIT_SUBCOMMANDS {
        for action in &every_action {
            let expected = families
                .iter()
                .any(|(f, actions)| *f == root && actions.contains(action));
            assert_eq!(
                is_git_subcommand(&format!("{root} {action}")),
                expected,
                "{root} {action}"
            );
        }
    }
    assert!(!is_git_subcommand("stash push now"));
}

#[test]
fn per_subcommand_capabilities() {
    let mut all: Vec<&str> = GIT_SUBCOMMANDS.to_vec();
    all.extend([
        "stash push",
        "stash apply",
        "commit-graph write",
        "maintenance run",
        "worktree add",
        "submodule update",
    ]);
    let no_eoo: Vec<&str> = all
        .iter()
        .copied()
        .filter(|s| !supports_end_of_options(s))
        .collect();
    assert_eq!(
        no_eoo,
        [
            "archive",
            "blame",
            "check-attr",
            "check-ref-format",
            "checkout",
            "reset",
            "restore",
            "stash",
            "submodule",
            "update-index",
            "var",
            "stash push",
            "submodule update",
        ]
    );
    let progress: Vec<&str> = all
        .iter()
        .copied()
        .filter(|s| supports_progress(s))
        .collect();
    assert_eq!(
        progress,
        [
            "checkout",
            "clone",
            "fetch",
            "gc",
            "pull",
            "push",
            "repack",
            "switch",
            "commit-graph write",
            "maintenance run",
            "worktree add",
            "submodule update",
        ]
    );
    let from_file: Vec<&str> = all
        .iter()
        .copied()
        .filter(|s| supports_pathspec_from_file(s))
        .collect();
    assert_eq!(
        from_file,
        [
            "add",
            "checkout",
            "commit",
            "reset",
            "restore",
            "rm",
            "stash push"
        ]
    );
}

#[test]
fn c_keys_and_pinned_configuration() {
    assert_eq!(
        ALLOWED_CONFIG_KEYS,
        [
            "advice.detachedHead",
            "advice.statusHints",
            "advice.commitBeforeMerge",
            "advice.resolveConflict",
            "advice.skippedCherryPicks",
            "commit.gpgSign",
            "commitGraph.readChangedPaths",
            "commitGraph.changedPathsVersion",
            "core.abbrev",
            "core.autocrlf",
            "core.commentChar",
            "core.commitGraph",
            "core.fsmonitor",
            "core.longpaths",
            "core.precomposeUnicode",
            "core.safecrlf",
            "core.splitIndex",
            "core.untrackedCache",
            "diff.algorithm",
            "diff.ignoreSubmodules",
            "diff.mnemonicPrefix",
            "diff.noprefix",
            "diff.relative",
            "diff.renameLimit",
            "diff.renames",
            "fetch.writeCommitGraph",
            "gc.auto",
            "gc.writeCommitGraph",
            "gpg.format",
            "i18n.commitEncoding",
            "init.defaultBranch",
            "log.decorate",
            "log.mailmap",
            "log.showSignature",
            "maintenance.auto",
            "merge.conflictStyle",
            "merge.renames",
            "pack.useBitmaps",
            "protocol.file.allow",
            "pull.rebase",
            "rebase.autoStash",
            "rerere.enabled",
            "status.relativePaths",
            "status.renames",
            "status.showUntrackedFiles",
            "status.submoduleSummary",
            "submodule.recurse",
            "tag.gpgSign",
            "user.email",
            "user.name",
            "user.signingKey",
        ]
    );
    assert_eq!(
        PINNED_CONFIG,
        [
            ("core.quotepath", "false"),
            ("color.ui", "never"),
            ("i18n.logOutputEncoding", "UTF-8"),
        ]
    );
    let base = b().sub("status");
    for value in ["true", "false", "yes", "no", "on", "off", "1", "0", "TRUE"] {
        assert!(
            base.config("core.fsmonitor", value)
                .build()
                .rejected
                .is_none(),
            "{value}"
        );
    }
    for value in ["", "2", "hook.sh", "truex"] {
        assert!(
            base.config("core.fsmonitor", value)
                .build()
                .rejected
                .is_some(),
            "{value}"
        );
    }
}

#[test]
fn environment_lists() {
    assert_eq!(
        INHERITED_ENV_ALLOWLIST,
        [
            "PATH",
            "HOME",
            "USERPROFILE",
            "APPDATA",
            "LOCALAPPDATA",
            "SystemRoot",
            "TEMP",
            "TMP",
            "TMPDIR",
            "LANG",
            "XDG_CONFIG_HOME",
            "XDG_RUNTIME_DIR",
            "GNUPGHOME",
            "SSH_AUTH_SOCK",
            "GIT_SSH",
            "GIT_SSH_COMMAND",
            "GIT_SSH_VARIANT",
            "SSH_ASKPASS",
            "SSH_ASKPASS_REQUIRE",
            "GIT_ASKPASS",
            "DISPLAY",
            "WAYLAND_DISPLAY",
            "XAUTHORITY",
            "DBUS_SESSION_BUS_ADDRESS",
            "GIT_SSL_CAINFO",
            "GIT_SSL_CAPATH",
            "SSL_CERT_FILE",
            "SSL_CERT_DIR",
        ]
    );
    assert_eq!(
        NEVER_INHERITED,
        [
            "GIT_DIR",
            "GIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_CONFIG*",
            "GIT_EXEC_PATH",
            "GIT_TRACE*",
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_OBJECT_DIRECTORY",
            "GIT_NAMESPACE",
            "GIT_COMMON_DIR",
            "GIT_CEILING_DIRECTORIES",
        ]
    );
    assert_eq!(
        PINNED_ENV,
        [
            ("GIT_TERMINAL_PROMPT", "0"),
            ("LC_ALL", "C"),
            ("GIT_FLUSH", "1")
        ]
    );
    assert_eq!(READ_ONLY_ENV, [("GIT_OPTIONAL_LOCKS", "0")]);
    assert_eq!(TRACE_ENV, [("GIT_TRACE_REDACT", "1")]);
    // Never inherited, not even by accident: TLS verification off, config redirection.
    for k in [
        "GIT_SSL_NO_VERIFY",
        "GIT_CONFIG_GLOBAL",
        "GIT_EXEC_PATH",
        "EDITOR",
    ] {
        assert!(!allowlisted(k), "{k}");
    }
    // Exact names match exactly; starred names by prefix.
    assert!(!is_never_inherited("GIT_DIRX", Platform::Linux));
    assert!(is_never_inherited("GIT_CONFIGX", Platform::Linux));
    assert!(is_never_inherited("GIT_TRACE", Platform::Linux));
    assert!(!is_never_inherited("XGIT_TRACE", Platform::Linux));
    assert!(!allowlisted("xhttp_proxy"));
    assert!(!allowlisted("http_proxyx"));
    assert!(allowlisted("FTP_PROXY"));
    assert!(is_allowlisted_env_key(
        "SystemRoot",
        Platform::Win32,
        NO_TRACE
    ));
    assert!(is_allowlisted_env_key(
        "SYSTEMROOT",
        Platform::Win32,
        NO_TRACE
    ));
    assert!(!allowlisted("SYSTEMROOT"));
    assert!(!is_allowlisted_env_key(
        "GIT_DIR",
        Platform::Win32,
        NO_TRACE
    ));
}

// ---- command-layer messages ----

fn check_message(m: &Message) {
    let parts: Vec<&str> = m.key.split('.').collect();
    assert!(
        parts.len() == 3
            && parts[0] == "error"
            && parts[1..]
                .iter()
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphabetic())),
        "{}",
        m.key
    );
    assert!(m.fallback.trim().len() > 5, "{}", m.key);
    let mut rest: &str = &m.fallback;
    while let Some(open) = rest.find('{') {
        let Some(close) = rest[open..].find('}') else {
            break;
        };
        let name = &rest[open + 1..open + close];
        if !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_') {
            assert!(m.param(name).is_some(), "{}: {{{name}}}", m.key);
        }
        rest = &rest[open + close + 1..];
    }
}

/// Every `invalidCommand('<key>'` of the TypeScript builder and validation sources.
const SOURCE_KEYS: &[&str] = &[
    "subcommand",
    "subcommandMissing",
    "configKey",
    "globalOption",
    "optionDangerous",
    "nul",
    "secretInArgv",
    "traceRedact",
    "envSyntax",
    "secretInEnv",
    "envKey",
    "optionSyntax",
    "optionControl",
    "optionManaged",
    "subcommandTwice",
    "optionName",
    "configControl",
    "configValue",
    "argEmpty",
    "pathspecEmpty",
    "envName",
    "envPinned",
    "envValue",
    "cwd",
    "timeout",
    "expectExit",
    "argDash",
    "progress",
    "stdinTwice",
];

/// TypeScript keys that only type-bypassing JavaScript values can produce (`valueType`,
/// `pathspecMagic`, `cancellable`): the Rust signatures make them unrepresentable.
const UNREPRESENTABLE_KEYS: &[&str] = &["valueType", "pathspecMagic", "cancellable"];

#[test]
fn every_rejection_carries_a_complete_translatable_message() {
    let s = Secret::new("message-test-secret");
    // The TypeScript builder list, in order; `None` marks the cases that pass values of the
    // wrong JavaScript type (impossible in Rust), so the golden catalog keys stay aligned.
    let builders: Vec<Option<GitCommandBuilder>> = vec![
        Some(b()),
        Some(b().sub("status").sub("log")),
        Some(b().sub("nope")),
        Some(b().sub("log").flag("x")),
        None, // flag(7)
        Some(b().sub("log").flag("-a\u{1}")),
        Some(b().sub("log").flag("--end-of-options")),
        Some(b().sub("log").flag("--exec=x")),
        Some(b().sub("log").flag(&format!("--x={}", s.expose()))),
        Some(b().sub("log").opt("--a=b", "c")),
        None, // opt('--a', 3)
        Some(b().sub("log").opt("--a", "b\0")),
        Some(b().sub("log").config("core.pager", "x")),
        Some(b().sub("log").config("undefined", "x")),
        Some(b().sub("log").config("user.name", "a\u{7}")),
        Some(b().sub("status").config("core.fsmonitor", "x")),
        None, // rev('-x'): Revspec::parse rejects it (checked below)
        None, // ref('-x'): RefName::parse rejects it (checked below)
        Some(b().sub("config").arg("")),
        Some(b().sub("checkout").arg("-x")),
        Some(b().sub("add").pathspecs(&[ps("")])),
        None, // magic 'nope'
        Some(b().sub("add").pathspecs(&[ps(s.expose())])),
        Some(b().sub("add").pathspecs(&[ps("a\0")])),
        Some(b().sub("log").env(&[("", "x")])),
        Some(b().sub("log").env(&[("LC_ALL", "x")])),
        None, // env({ A: 1 })
        Some(b().sub("log").env(&[("A", s.expose())])),
        Some(b().sub("log").cwd("")),
        Some(b().sub("log").timeout(Duration::ZERO)),
        Some(b().sub("log").expect_exit(&[-1])),
        None, // cancellable('x')
        Some(b().sub("status").progress()),
        Some(b().sub("cat-file").interactive_stdin().stdin("x")),
    ];
    let v = b().sub("status").build();
    let tampered: Vec<GitCommand> = vec![
        GitCommand {
            subcommand: "nope".to_owned(),
            ..v.clone()
        },
        GitCommand {
            args: vec!["--no-pager".to_owned()],
            ..v.clone()
        },
        GitCommand {
            args: ["-c", "core.pager=x", "status"].map(str::to_owned).to_vec(),
            ..v.clone()
        },
        GitCommand {
            args: ["--git-dir=x", "status"].map(str::to_owned).to_vec(),
            ..v.clone()
        },
        GitCommand {
            args: ["status", "a\0"].map(str::to_owned).to_vec(),
            ..v.clone()
        },
        GitCommand {
            args: vec!["status".to_owned(), s.expose().to_owned()],
            ..v.clone()
        },
        GitCommand {
            env: env_map(&[("A=", "x")]),
            ..v.clone()
        },
        GitCommand {
            env: env_map(&[("EDITOR", "x")]),
            ..v.clone()
        },
        GitCommand {
            env: env_map(&[("X", s.expose())]),
            extra_env_keys: vec!["X".to_owned()],
            ..v.clone()
        },
        GitCommand {
            inherit_trace: true,
            ..v
        },
    ];
    let golden = gitaverse_test_support::golden::read_json(
        &gitaverse_test_support::golden::golden_dir(env!("CARGO_MANIFEST_DIR"), "command")
            .join("git-2.43.0")
            .join("messages.expected.json"),
    );
    let mut keys: Vec<&'static str> = Vec::new();
    let compare = |label: String, m: &Message| {
        let mut actual = serde_json::to_value(m).unwrap();
        let mut expected = golden[&label].clone();
        // TypeScript always writes `params` for command-layer messages; serde omits empty ones.
        for value in [&mut actual, &mut expected] {
            if let Some(obj) = value.as_object_mut()
                && obj
                    .get("params")
                    .is_some_and(|p| p == &serde_json::json!({}))
            {
                obj.remove("params");
            }
        }
        assert_eq!(actual, expected, "{label}");
    };
    for (i, builder) in builders.iter().enumerate() {
        let Some(builder) = builder else {
            continue;
        };
        let e = builder.build().rejected.expect("expected a rejection");
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        check_message(e.message());
        keys.push(e.message().key);
        compare(format!("builder {i:02}"), e.message());
    }
    for (j, cmd) in tampered.iter().enumerate() {
        let e = unwrap_err(validate_command(cmd));
        check_message(e.message());
        keys.push(e.message().key);
        compare(format!("validate {:02}", builders.len() + j), e.message());
    }
    // Keys whose TypeScript case used a wrong JavaScript type, produced the Rust way (outside
    // the golden catalog).
    let e = b()
        .sub("log")
        .env(&[("A", "x\0")])
        .build()
        .rejected
        .expect("expected a rejection");
    check_message(e.message());
    keys.push(e.message().key);
    // The domain rejections of the two typed rows.
    for (label, e) in [
        ("builder 16", Revspec::parse("-x").unwrap_err()),
        ("builder 17", RefName::parse("-x").unwrap_err()),
    ] {
        check_message(e.message());
        compare(label.to_owned(), e.message());
    }
    let missing: Vec<&&str> = SOURCE_KEYS
        .iter()
        .filter(|k| !keys.contains(&format!("error.gitCommand.{k}").as_str()))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
    assert_eq!(UNREPRESENTABLE_KEYS.len(), 3);
}

#[test]
fn keeps_pathspecs_in_argv_up_to_the_budget_and_moves_them_to_stdin_beyond() {
    let half = PATHSPEC_ARGV_BUDGET / 2;
    let fits = b()
        .sub("add")
        .pathspecs(&[
            ps(&"a".repeat(half - 1)),
            ps(&"b".repeat(PATHSPEC_ARGV_BUDGET - half - 1)),
        ])
        .build();
    assert!(fits.args.iter().any(|a| a == "--"));
    let over = b()
        .sub("add")
        .pathspecs(&[
            ps(&"a".repeat(half)),
            ps(&"b".repeat(PATHSPEC_ARGV_BUDGET - half)),
        ])
        .build();
    assert!(over.args.iter().any(|a| a == "--pathspec-from-file=-"));
}

#[test]
fn accepts_the_boundary_values_of_exit_codes_and_argument_shapes() {
    assert_eq!(
        b().sub("diff").expect_exit(&[0, 255]).build().expected_exit,
        [0, 255]
    );
    let cmd = b().sub("log").opt("-n", "").build();
    assert_eq!(cmd.args[cmd.args.len() - 2..], ["-n", ""]);
    assert!(b().sub("log").flag("-z").build().rejected.is_none());
    assert_eq!(
        b().sub("log").flag("--a=b").build().args.last().unwrap(),
        "--a=b"
    );
    assert_eq!(b().sub("log").no_timeout().build().timeout, None);
    // The subcommand may come first (no global options) for hand-built commands.
    let v = b().sub("status").build();
    assert!(validate_command(&with_args(&["status", "--porcelain"])).is_ok());
    assert!(
        validate_command(&GitCommand {
            args: vec!["-c".to_owned()],
            subcommand: "status".to_owned(),
            ..v.clone()
        })
        .is_err()
    );
    let stash = |args: &[&str]| GitCommand {
        subcommand: "stash push".to_owned(),
        args: args.iter().map(|a| (*a).to_owned()).collect(),
        ..v.clone()
    };
    assert!(validate_command(&stash(&["stash", "push"])).is_ok());
    assert!(validate_command(&stash(&["stash"])).is_err());
    assert!(validate_command(&stash(&["push", "stash"])).is_err());
}

// ---- GitCommandBuilder safety properties ----

fn arb_value() -> impl Strategy<Value = String> {
    prop_oneof![
        ".{0,12}",
        ".{0,12}".prop_map(|s| format!("-{s}")),
        "\\PC{0,12}",
        prop::sample::select(vec![
            "HEAD", "main~2", "-n", "--all", "a b", "C:\\x y", "\r\n", "ünï", ":(glob)*", "@{-1}",
        ])
        .prop_map(str::to_owned),
    ]
}

fn arb_sub() -> impl Strategy<Value = String> {
    let mut all: Vec<String> = GIT_SUBCOMMANDS.iter().map(|s| (*s).to_owned()).collect();
    all.extend(["stash push", "stash apply", "worktree add"].map(str::to_owned));
    prop::sample::select(all)
}

#[derive(Debug, Clone)]
enum Op {
    Flag(String),
    Opt(String, String),
    Config(String, String),
    Rev(String),
    Ref(String),
    Arg(String),
    Pathspecs(Vec<(String, Option<PathspecMagic>)>),
    Env(String, String),
    Stdin(String),
    ReadOnly,
}

fn arb_magic() -> impl Strategy<Value = Option<PathspecMagic>> {
    prop::option::of(prop::sample::select(vec![
        PathspecMagic::Literal,
        PathspecMagic::Glob,
        PathspecMagic::Exclude,
        PathspecMagic::Top,
        PathspecMagic::Icase,
    ]))
}

fn arb_ref_name() -> impl Strategy<Value = String> {
    "refs/(heads|tags|remotes/origin)/[a-z][a-z0-9_/.-]{0,10}[a-z0-9]"
        .prop_filter("valid ref name", |s| RefName::parse(s).is_ok())
}

fn arb_ops(secret_value: String) -> impl Strategy<Value = Vec<Op>> {
    let s1 = secret_value.clone();
    let s2 = secret_value;
    let v = prop_oneof![
        4 => arb_value(),
        1 => Just(s1),
        1 => arb_value().prop_map(move |x| format!("{x}{s2}")),
    ];
    let op = prop_oneof![
        v.clone().prop_map(|x| Op::Flag(format!("-{x}"))),
        (
            prop::sample::select(vec!["--format", "-n", "--grep", "-m"]),
            v.clone()
        )
            .prop_map(|(n, x)| Op::Opt(n.to_owned(), x)),
        (
            prop::sample::select(ALLOWED_CONFIG_KEYS.to_vec()),
            v.clone()
        )
            .prop_map(|(k, x)| Op::Config(k.to_owned(), x)),
        v.clone().prop_map(Op::Rev),
        arb_ref_name().prop_map(Op::Ref),
        v.clone().prop_map(Op::Arg),
        prop::collection::vec((prop_oneof![v.clone(), ".{1,12}"], arb_magic()), 0..4)
            .prop_map(Op::Pathspecs),
        (
            prop::sample::select(vec!["X_EXTRA", "GIT_INDEX_FILE", "HOME", "LANG"]),
            v.clone()
        )
            .prop_map(|(k, x)| Op::Env(k.to_owned(), x)),
        v.prop_map(Op::Stdin),
        Just(Op::ReadOnly),
    ];
    prop::collection::vec(op, 0..10)
}

/// Applies `op`; a value `Revspec` cannot represent is skipped (the TypeScript builder
/// rejected it, which the Rust type rules out).
fn apply(builder: GitCommandBuilder, op: &Op) -> GitCommandBuilder {
    match op {
        Op::Flag(f) => builder.flag(f),
        Op::Opt(n, v) => builder.opt(n, v),
        Op::Config(k, v) => builder.config(k, v),
        Op::Rev(r) => match Revspec::parse(r) {
            Ok(r) => builder.rev(&r),
            Err(_) => builder,
        },
        Op::Ref(r) => builder.ref_name(&RefName::parse(r).unwrap()),
        Op::Arg(a) => builder.arg(a),
        Op::Pathspecs(specs) => {
            let specs: Vec<Pathspec> = specs
                .iter()
                .map(|(p, m)| Pathspec {
                    path: p.clone(),
                    magic: *m,
                })
                .collect();
            builder.pathspecs(&specs)
        }
        Op::Env(k, v) => builder.env(&[(k, v)]),
        Op::Stdin(s) => builder.stdin(s.as_str()),
        Op::ReadOnly => builder.read_only(),
    }
}

fn has_control(s: &str) -> bool {
    s.chars().any(|c| (c as u32) < 0x20 || c == '\u{7f}')
}

proptest! {
    #[test]
    fn a_secret_never_appears_in_argv_or_env_a_command_using_one_is_rejected(
        raw in "[^\0]{6,16}",
        sub in arb_sub(),
        counter in 0u32..1_000_000,
    ) {
        let secret = Secret::new(format!("Zq{counter}~{raw}"));
        let value = secret.expose().to_owned();
        let mut runner = proptest::test_runner::TestRunner::new(ProptestConfig::with_cases(5));
        runner
            .run(&arb_ops(value.clone()), |ops| {
                let cmd = ops
                    .iter()
                    .fold(b().sub(&sub), apply)
                    .build();
                let leaks = cmd.args.iter().any(|a| a.contains(&value))
                    || cmd.env.values().any(|v| v.contains(&value))
                    || cmd.redacted_argv.iter().any(|a| a.contains(&value));
                if cmd.rejected.is_none() {
                    prop_assert!(!leaks);
                }
                // redactedArgv never leaks, rejected or not.
                prop_assert!(!cmd.redacted_argv.iter().any(|a| a.contains(&value)));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn revisions_never_start_with_dash_and_follow_end_of_options_where_supported(
        sub in arb_sub(),
        raw in prop::collection::vec(arb_value(), 1..4),
    ) {
        // TS casts every raw value and expects the builder to reject the invalid ones; here
        // `Revspec::parse` is the gate, and it must reject exactly those values.
        for r in &raw {
            let invalid = r.is_empty() || r.starts_with('-') || has_control(r);
            prop_assert_eq!(Revspec::parse(r).is_err(), invalid);
        }
        let revs: Vec<Revspec> = raw.iter().filter_map(|r| Revspec::parse(r).ok()).collect();
        // Every value was rejected (TS: the command is rejected). Returning instead of
        // `prop_assume!` keeps the case a success, so `PROPTEST_CASES=10000` never hits the
        // global reject limit.
        if revs.is_empty() {
            return Ok(());
        }
        let cmd = revs.iter().fold(b().sub(&sub), |b, r| b.rev(r)).build();
        prop_assert!(cmd.rejected.is_none());
        let tail = &cmd.args[cmd.args.len() - revs.len()..];
        let texts: Vec<&str> = revs.iter().map(Revspec::as_str).collect();
        prop_assert_eq!(tail, texts.as_slice());
        for r in tail {
            prop_assert!(!r.starts_with('-') && !has_control(r) && !r.is_empty());
        }
        if supports_end_of_options(&sub) {
            prop_assert_eq!(&cmd.args[cmd.args.len() - revs.len() - 1], "--end-of-options");
        }
    }

    #[test]
    fn every_pathspec_follows_double_dash_or_travels_on_stdin(
        sub in arb_sub(),
        specs in prop::collection::vec(arb_value().prop_filter("non-empty", |p| !p.is_empty() && !p.contains('\0')), 0..6),
        flags in prop::collection::vec(arb_value(), 0..3),
    ) {
        let pathspecs: Vec<Pathspec> = specs.iter().map(|p| ps(p)).collect();
        let mut builder = b().sub(&sub).pathspecs(&pathspecs);
        for f in &flags {
            builder = builder.flag(&format!("-{f}"));
        }
        let cmd = builder.build();
        if cmd.rejected.is_none() {
            // A pathspec may itself be "--": locate the separator by position, not by search.
            let dd = cmd.args.len() - specs.len() - 1;
            prop_assert_eq!(&cmd.args[dd], "--");
            prop_assert_eq!(&cmd.args[dd + 1..], specs.as_slice());
            // `check-ignore` refuses pathspec magic, so it alone runs without the switch.
            prop_assert_eq!(
                cmd.args.iter().any(|a| a == "--literal-pathspecs"),
                sub != "check-ignore"
            );
        }
    }

    #[test]
    fn env_keys_are_a_subset_of_allowlist_extras_and_pinned_and_the_result_revalidates(
        inherited in prop::collection::btree_map(
            prop_oneof![
                prop::sample::select(vec![
                    "PATH", "HOME", "LANG", "GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE",
                    "GIT_CONFIG_GLOBAL", "GIT_TRACE", "EDITOR", "http_proxy", "Path",
                ]).prop_map(str::to_owned),
                ".{1,8}",
            ],
            ".{0,8}",
            0..12,
        ),
        extras in prop::collection::btree_map(
            prop::sample::select(vec!["GIT_INDEX_FILE", "X_ONE", "X_TWO"]).prop_map(str::to_owned),
            ".{0,6}",
            0..3,
        ),
        read_only in any::<bool>(),
        platform in prop::sample::select(vec![Platform::Linux, Platform::Win32, Platform::Darwin]),
    ) {
        let mut inst = fake_installation(InstOpts { platform, ..InstOpts::default() });
        inst.env = inherited;
        let extra: Vec<(&String, &String)> = extras.iter().collect();
        let mut builder = GitCommandBuilder::new(Some(&fake_repo("repo-1", false)), &inst)
            .sub("status")
            .env(&extra);
        if read_only {
            builder = builder.read_only();
        }
        let cmd = builder.build();
        if cmd.rejected.is_some() {
            prop_assert!(extras.values().any(|v| v.contains('\0') || contains_secret(v)));
            return Ok(());
        }
        for k in cmd.env.keys() {
            let ok = is_allowlisted_env_key(k, platform, NO_TRACE)
                || extras.contains_key(k)
                || PINNED_ENV.iter().any(|(p, _)| p == k)
                || (read_only && READ_ONLY_ENV.iter().any(|(p, _)| p == k));
            prop_assert!(ok, "{}", k);
        }
        for (k, v) in PINNED_ENV {
            prop_assert_eq!(cmd.env.get(k).map(String::as_str), Some(v));
        }
        prop_assert_eq!(cmd.env.get("GIT_OPTIONAL_LOCKS").map(String::as_str) == Some("0"), read_only);
        prop_assert!(validate_command(&cmd).is_ok());
    }

    #[test]
    fn every_non_rejected_command_passes_run_time_validation(
        sub in arb_sub(),
        ops in arb_ops("never-used-secret-placeholder".to_owned()),
    ) {
        let cmd = ops.iter().fold(b().sub(&sub), apply).build();
        prop_assert_eq!(validate_command(&cmd).is_ok(), cmd.rejected.is_none());
    }
}

#[test]
fn the_anthropic_credentials_are_never_inherited_nor_accepted_as_extras() {
    let vars = env_map(&[
        ("ANTHROPIC_API_KEY", "sk-ant-sentinel-git-not-real"),
        ("ANTHROPIC_AUTH_TOKEN", "t"),
        ("PATH", "/bin"),
    ]);
    for platform in [Platform::Linux, Platform::Win32] {
        assert_eq!(
            filter_inherited_env(&vars, platform, TRACE),
            env_map(&[("PATH", "/bin")])
        );
    }
    assert_eq!(
        rejection(&b().sub("log").env(&[("ANTHROPIC_API_KEY", "x")])),
        "error.gitCommand.scrubbedEnv"
    );
    assert_eq!(
        rejection(&b().sub("log").env(&[("anthropic_auth_token", "x")])),
        "error.gitCommand.scrubbedEnv"
    );
}

#[test]
fn check_ignore_gets_no_literal_pathspecs_switch() {
    let cmd = b()
        .sub("check-ignore")
        .flag("--no-index")
        .flag("--stdin")
        .build();
    assert!(
        !cmd.args.iter().any(|a| a == "--literal-pathspecs"),
        "{:?}",
        cmd.args
    );
    let log = b().sub("log").build();
    assert!(log.args.iter().any(|a| a == "--literal-pathspecs"));
}
