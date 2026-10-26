//! Contract of `CommitPort` (ADR-0003 layer C; port of `commit.contract.ts`).

use gitaverse_domain::{Identity, SignatureState, SignatureStatus};
use gitaverse_kernel::{DetailValue, ErrorCode};
use gitaverse_ports::{CommitOptions, CommitPort, SignMode};
use gitaverse_testing::contract::{ContractMake, ContractScenarioName as S};

use crate::support::{
    WriteSubject, expect_err, git, git_raw, make_executable, o, oid, run_git, unwrap, write,
};

/// The subject of every case.
pub type Subject = WriteSubject<dyn CommitPort>;
type Make = ContractMake<Subject>;

fn msg(message: &str) -> CommitOptions {
    CommitOptions {
        message: message.to_owned(),
        ..CommitOptions::default()
    }
}

fn empty_allowed(message: &str) -> CommitOptions {
    CommitOptions {
        allow_empty: true,
        ..msg(message)
    }
}

// commit

pub async fn commits_the_index_and_returns_the_new_head_message_kept_exactly(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let parent = repo.oid("c").to_owned();
    write(repo, "README.md", "changed\n");
    run_git(repo, &["add", "--", "README.md"]);
    let message = "Subject with ünïcødé — and \"quotes\"\n\n#not a comment\nBody line\n";
    let created = unwrap(s.port.commit(&s.info, &msg(message), &o()).await);
    assert_eq!(created.as_str(), git(repo, &["rev-parse", "HEAD"]));
    assert_eq!(git(repo, &["rev-parse", "HEAD^"]), parent);
    assert_eq!(
        git_raw(repo, &["log", "-1", "--format=%B"]),
        format!("{message}\n")
    );
    assert_eq!(git(repo, &["status", "--porcelain"]), "");
}

pub async fn makes_the_first_commit_of_an_unborn_branch(make: &Make) {
    let s = make.make(S::Empty).await;
    let repo = &s.repo.repo;
    write(repo, "a.txt", "a\n");
    run_git(repo, &["add", "--", "a.txt"]);
    let created = unwrap(s.port.commit(&s.info, &msg("root"), &o()).await);
    assert_eq!(git(repo, &["rev-list", "--count", "HEAD"]), "1");
    assert_eq!(
        created.as_str(),
        git(repo, &["rev-parse", "refs/heads/main"])
    );
}

pub async fn amends_head_keeping_its_parent(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "amended\n");
    run_git(repo, &["add", "--", "README.md"]);
    let opts = CommitOptions {
        amend: true,
        ..msg("amended c")
    };
    let created = unwrap(s.port.commit(&s.info, &opts, &o()).await);
    assert_ne!(created.as_str(), repo.oid("c"));
    assert_eq!(git(repo, &["rev-parse", "HEAD^"]), repo.oid("b"));
    assert_eq!(git(repo, &["log", "-1", "--format=%s"]), "amended c");
}

pub async fn sets_the_author_and_date_and_resets_the_author_on_amend(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    let authored = CommitOptions {
        author: Some(Identity::new("Ada Lovelace", "ada@example.com")),
        date: Some("2020-01-02T03:04:05Z".to_owned()),
        ..empty_allowed("authored")
    };
    unwrap(s.port.commit(&s.info, &authored, &o()).await);
    assert_eq!(
        git(repo, &["log", "-1", "--format=%an <%ae> %aI"]),
        "Ada Lovelace <ada@example.com> 2020-01-02T03:04:05+00:00"
    );
    let reset = CommitOptions {
        amend: true,
        reset_author: true,
        ..empty_allowed("reset")
    };
    unwrap(s.port.commit(&s.info, &reset, &o()).await);
    assert_eq!(
        git(repo, &["log", "-1", "--format=%an <%ae>"]),
        "Fixture User <fixture@example.com>"
    );
}

pub async fn creates_an_empty_commit_only_with_allow_empty(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port.commit(&s.info, &msg("nothing"), &o()).await,
        ErrorCode::NothingToCommit,
    );
    unwrap(s.port.commit(&s.info, &empty_allowed("empty"), &o()).await);
    assert_eq!(git(&s.repo.repo, &["log", "-1", "--format=%s"]), "empty");
}

pub async fn commits_unsigned_with_sign_false_even_when_commit_gpg_sign_is_set(make: &Make) {
    let s = make.make(S::Basic).await;
    let repo = &s.repo.repo;
    run_git(repo, &["config", "commit.gpgSign", "true"]);
    let opts = CommitOptions {
        sign: SignMode::NoSign,
        ..empty_allowed("unsigned")
    };
    let created = unwrap(s.port.commit(&s.info, &opts, &o()).await);
    assert!(!git_raw(repo, &["cat-file", "commit", created.as_str()]).contains("gpgsig"));
}

pub async fn refuses_an_empty_message_and_reset_author_without_amend_with_invalid_argument(
    make: &Make,
) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port.commit(&s.info, &msg("  \n"), &o()).await,
        ErrorCode::InvalidArgument,
    );
    let opts = CommitOptions {
        reset_author: true,
        ..empty_allowed("x")
    };
    expect_err(
        s.port.commit(&s.info, &opts, &o()).await,
        ErrorCode::InvalidArgument,
    );
}

pub async fn reports_hook_rejected_with_the_hook_output_and_skips_hooks_with_no_verify(
    make: &Make,
) {
    let s = make.make(S::HooksReject).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "changed\n");
    run_git(repo, &["add", "--", "README.md"]);
    let e = expect_err(
        s.port.commit(&s.info, &msg("blocked"), &o()).await,
        ErrorCode::HookRejected,
    );
    let output = e
        .details()
        .get("hookOutput")
        .and_then(DetailValue::as_str)
        .unwrap_or_default()
        .to_owned();
    assert!(output.contains("rejected by hook"), "{output:?}");
    assert_eq!(git(repo, &["rev-parse", "HEAD"]), repo.oid("a"));
    let skip = CommitOptions {
        no_verify: true,
        ..msg("skipped")
    };
    unwrap(s.port.commit(&s.info, &skip, &o()).await);
    assert_eq!(git(repo, &["log", "-1", "--format=%s"]), "skipped");
}

pub async fn reports_the_commit_msg_hook_too(make: &Make) {
    let s = make.make(S::HooksReject).await;
    let repo = &s.repo.repo;
    run_git(repo, &["config", "core.hooksPath", "custom-hooks"]);
    write(
        repo,
        "custom-hooks/commit-msg",
        "#!/bin/sh\necho \"message rejected\" >&2\nexit 1\n",
    );
    make_executable(&repo.path().join("custom-hooks/commit-msg"));
    run_git(repo, &["add", "--", "custom-hooks"]);
    let e = expect_err(
        s.port.commit(&s.info, &msg("blocked"), &o()).await,
        ErrorCode::HookRejected,
    );
    let output = e
        .details()
        .get("hookOutput")
        .and_then(DetailValue::as_str)
        .unwrap_or_default()
        .to_owned();
    assert!(output.contains("message rejected"), "{output:?}");
    assert_eq!(
        e.details().get("hooks"),
        Some(&DetailValue::from(vec!["commit-msg"]))
    );
}

pub async fn reports_conflict_with_unmerged_paths(make: &Make) {
    let s = make.make(S::Conflict).await;
    expect_err(
        s.port.commit(&s.info, &msg("merge"), &o()).await,
        ErrorCode::Conflict,
    );
}

pub async fn reports_index_locked_while_index_lock_exists(make: &Make) {
    let s = make.make(S::IndexLocked).await;
    expect_err(
        s.port.commit(&s.info, &empty_allowed("x"), &o()).await,
        ErrorCode::IndexLocked,
    );
}

pub async fn commits_in_a_sha256_repository(make: &Make) {
    let s = make.make(S::Sha256).await;
    let repo = &s.repo.repo;
    write(repo, "README.md", "sha256\n");
    run_git(repo, &["add", "--", "README.md"]);
    let created = unwrap(s.port.commit(&s.info, &msg("on sha256"), &o()).await);
    assert_eq!(created.as_str().len(), 64);
    assert!(created.as_str().chars().all(|c| c.is_ascii_hexdigit()));
    assert_eq!(created.as_str(), git(repo, &["rev-parse", "HEAD"]));
}

// verify

pub async fn reports_state_none_for_an_unsigned_commit(make: &Make) {
    let s = make.make(S::Basic).await;
    let c = oid(s.repo.repo.oid("c"));
    assert_eq!(
        unwrap(s.port.verify(&s.info, &c, &o()).await),
        SignatureStatus {
            state: SignatureState::None,
            signer: None,
            key: None,
        }
    );
}

pub async fn reports_not_found_for_a_commit_that_does_not_exist(make: &Make) {
    let s = make.make(S::Basic).await;
    expect_err(
        s.port
            .verify(
                &s.info,
                &oid("0123456789abcdef0123456789abcdef01234567"),
                &o(),
            )
            .await,
        ErrorCode::NotFound,
    );
}

/// Binds the suite: one `#[test]` per case.
macro_rules! commit_contract {
    ($(#[$attr:meta])* $label:ident, $make:expr) => {
        gitaverse_testing::bind_contract!(
            $(#[$attr])* $label, crate::contracts::commit, $make;
            commits_the_index_and_returns_the_new_head_message_kept_exactly,
            makes_the_first_commit_of_an_unborn_branch,
            amends_head_keeping_its_parent,
            sets_the_author_and_date_and_resets_the_author_on_amend,
            creates_an_empty_commit_only_with_allow_empty,
            commits_unsigned_with_sign_false_even_when_commit_gpg_sign_is_set,
            refuses_an_empty_message_and_reset_author_without_amend_with_invalid_argument,
            reports_hook_rejected_with_the_hook_output_and_skips_hooks_with_no_verify,
            reports_the_commit_msg_hook_too,
            reports_conflict_with_unmerged_paths,
            reports_index_locked_while_index_lock_exists,
            commits_in_a_sha256_repository,
            reports_state_none_for_an_unsigned_commit,
            reports_not_found_for_a_commit_that_does_not_exist,
        );
    };
}
