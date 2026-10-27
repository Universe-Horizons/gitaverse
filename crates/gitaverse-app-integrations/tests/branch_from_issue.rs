//! Port of `integrations/branch-from-issue.test.ts` and `branch-from-issue.prop.test.ts`:
//! `issue_branch_type`, `render_branch_name` (F-124) and `BranchFromIssue`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::needless_pass_by_value,
    clippy::items_after_statements,
    clippy::type_complexity,
    clippy::many_single_char_names,
    clippy::unnecessary_literal_bound,
    clippy::single_match_else,
    clippy::unused_async,
    clippy::option_option,
    clippy::collapsible_if,
    clippy::assert_is_empty,
    reason = "test code: failures are assertions"
)]

mod support;

use std::sync::{Arc, Mutex};

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_integrations::{
    BranchCommands, BranchFromIssue, BranchFromIssueDeps, BranchFromIssueRequest,
    BranchNameContext, BranchNameOptions, BranchSeparator, DEFAULT_BRANCH_TEMPLATE,
    DefaultTrackerService, issue_branch_type, render_branch_name,
};
use gitaverse_app_local::{
    BranchCreateRequest, BranchCreateResult, CheckoutHead, CheckoutHeadKind, CheckoutPolicy,
    CheckoutRequest, CheckoutResult, SetUpstreamResult,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::RefName;
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, CancellationToken, ErrorCode, Result};
use gitaverse_ports::{HostedIssue, HostedIssueState, HostedRepoId};
use gitaverse_testing::{DocumentStoreOp, InMemoryDocumentStore};
use proptest::prelude::*;
use support::{FakeSessionOptions, block, code_of, err, fake_session, lock, must, user};

fn issue(f: impl FnOnce(&mut HostedIssue)) -> HostedIssue {
    let mut i = HostedIssue {
        number: 42,
        key: "#42".into(),
        title: "Add dark mode".into(),
        body: String::new(),
        state: HostedIssueState::Open,
        author: user("ann"),
        web_url: "https://fake.example/acme/app/issues/42".into(),
        labels: vec![],
        assignees: vec![],
        created_at: 0,
        updated_at: 0,
    };
    f(&mut i);
    i
}

fn repo() -> HostedRepoId {
    HostedRepoId {
        host: "fake.example".into(),
        owner: "Acme".into(),
        name: "App".into(),
    }
}

fn labels(l: &[&str]) -> Vec<String> {
    l.iter().map(|s| (*s).to_owned()).collect()
}

#[test]
fn issue_branch_type_maps_labels() {
    let rows: [(&[&str], &str); 11] = [
        (&["bug"], "fix"),
        (&["Type: Bug"], "fix"),
        (&["kind/bug"], "fix"),
        (&["enhancement"], "feature"),
        (&["Feature Request"], "feature"),
        (&["documentation"], "docs"),
        (&["refactoring"], "chore"),
        (&["tech-debt"], "chore"),
        (&["question"], "issue"),
        (&[], "issue"),
        (&["question", " bug "], "fix"),
    ];
    for (l, t) in rows {
        assert_eq!(issue_branch_type(&labels(l)), t, "{l:?}");
    }
}

#[test]
fn default_template() {
    assert_eq!(DEFAULT_BRANCH_TEMPLATE, "{type}/{number}-{title}");
    assert_eq!(
        must(render_branch_name(
            &issue(|i| i.labels = labels(&["enhancement"])),
            &BranchNameContext::default(),
            &BranchNameOptions::default()
        )),
        "feature/42-add-dark-mode"
    );
}

#[test]
fn templates_render_valid_names() {
    let ctx = BranchNameContext {
        login: Some("Ann Smith".into()),
        repo: Some(repo()),
        provider_id: Some("fake".into()),
    };
    let rows: [(&str, &str, BranchNameOptions, &str); 13] = [
        (
            "{number}-{title}",
            "Fix: crash on start!!",
            BranchNameOptions::default(),
            "42-fix-crash-on-start",
        ),
        (
            "{key}_{title}",
            "Ünïcödé çhars",
            BranchNameOptions {
                separator: Some(BranchSeparator::Underscore),
                ..BranchNameOptions::default()
            },
            "42_unicode_chars",
        ),
        (
            "{login}/{key}",
            "x",
            BranchNameOptions::default(),
            "ann-smith/42",
        ),
        (
            "{owner}/{repo}/{number}",
            "x",
            BranchNameOptions::default(),
            "acme/app/42",
        ),
        (
            "{provider}-{number}",
            "x",
            BranchNameOptions::default(),
            "fake-42",
        ),
        (
            "{type}/{number}-{title}",
            "日本語のタイトル",
            BranchNameOptions::default(),
            "issue/42-日本語のタイトル",
        ),
        (
            "{number}-{title}",
            "Ends with .lock",
            BranchNameOptions::default(),
            "42-ends-with-lock",
        ),
        (
            "{number}-{title}",
            "a..b ~^:?*[\\ @{ c",
            BranchNameOptions::default(),
            "42-a-b-c",
        ),
        (
            "{number}-{title}",
            "MiXeD Case",
            BranchNameOptions {
                lowercase: Some(false),
                ..BranchNameOptions::default()
            },
            "42-MiXeD-Case",
        ),
        (
            "feature//{number}..{title}/",
            "x",
            BranchNameOptions::default(),
            "feature/42.x",
        ),
        (
            ".hidden/{number}",
            "x",
            BranchNameOptions::default(),
            "hidden/42",
        ),
        ("{number}.lock", "x", BranchNameOptions::default(), "42"),
        (
            "prefix @{number}",
            "x",
            BranchNameOptions::default(),
            "prefix-42",
        ),
    ];
    for (template, title, opts, expected) in rows {
        let name = must(render_branch_name(
            &issue(|i| i.title = title.into()),
            &ctx,
            &BranchNameOptions {
                template: Some(template.into()),
                ..opts
            },
        ));
        assert_eq!(name, expected, "{template} with {title:?}");
    }
}

#[test]
fn truncates_at_a_word_boundary_within_max_length() {
    let name = must(render_branch_name(
        &issue(|i| i.title = "one two three four five six seven eight nine ten eleven".into()),
        &BranchNameContext::default(),
        &BranchNameOptions {
            max_length: Some(30),
            ..BranchNameOptions::default()
        },
    ));
    assert!(name.encode_utf16().count() <= 30);
    assert_eq!(name, "issue/42-one-two-three-four");
}

#[test]
fn never_splits_a_surrogate_pair() {
    let name = must(render_branch_name(
        &issue(|i| i.title = "😀".repeat(40)),
        &BranchNameContext::default(),
        &BranchNameOptions {
            max_length: Some(20),
            ..BranchNameOptions::default()
        },
    ));
    assert!(name.encode_utf16().count() <= 20);
    // A Rust string cannot hold a lone surrogate: the name is valid UTF-8 by construction.
    assert!(String::from_utf16(&name.encode_utf16().collect::<Vec<_>>()).is_ok());
}

#[test]
fn falls_back_to_issue_n_when_nothing_usable_remains() {
    let render = |title: &str, template: &str| {
        must(render_branch_name(
            &issue(|i| i.title = title.into()),
            &BranchNameContext::default(),
            &BranchNameOptions {
                template: Some(template.into()),
                ..BranchNameOptions::default()
            },
        ))
    };
    assert_eq!(render("!!!", "{title}"), "issue-42");
    assert_eq!(render("Add dark mode", "{login}"), "issue-42");
    assert_eq!(render("Add dark mode", "@"), "issue-42");
}

#[test]
fn rejects_unknown_tokens_unbalanced_braces_and_empty_or_huge_templates() {
    for template in ["{nope}", "{number", "x}", "", &"x".repeat(513)] {
        assert_eq!(
            code_of(&render_branch_name(
                &issue(|_| {}),
                &BranchNameContext::default(),
                &BranchNameOptions {
                    template: Some(template.to_owned()),
                    ..BranchNameOptions::default()
                }
            )),
            ErrorCode::InvalidArgument,
            "{template}"
        );
    }
}

const TOKENS: [&str; 8] = [
    "{number}",
    "{key}",
    "{title}",
    "{type}",
    "{login}",
    "{owner}",
    "{repo}",
    "{provider}",
];
const PARTS: [&str; 11] = [
    "/", "-", "_", ".", "..", " ", "@", "~", "x", "feat/", ".lock",
];

fn template() -> impl Strategy<Value = String> {
    prop::collection::vec(
        prop_oneof![
            prop::sample::select(TOKENS.to_vec()),
            prop::sample::select(PARTS.to_vec())
        ],
        1..=8,
    )
    .prop_map(|parts| parts.concat())
}

fn separator() -> impl Strategy<Value = BranchSeparator> {
    prop::sample::select(vec![
        BranchSeparator::Dash,
        BranchSeparator::Underscore,
        BranchSeparator::Dot,
    ])
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(500))]

    #[test]
    fn always_yields_a_valid_bounded_branch_name_for_arbitrary_titles_keys_logins_and_templates(
        tpl in template(),
        title in "\\PC{0,120}",
        key in ".{0,20}",
        login in "\\PC{0,15}",
        label_list in prop::collection::vec(".{0,12}", 0..=3),
        number in 1_u64..=10_000_000,
        max_length in 0_usize..=200,
        sep in separator(),
        lowercase in any::<bool>(),
    ) {
        let r = render_branch_name(
            &issue(|i| {
                i.number = number;
                i.key.clone_from(&key);
                i.title.clone_from(&title);
                i.labels.clone_from(&label_list);
            }),
            &BranchNameContext {
                login: Some(login.clone()),
                repo: Some(HostedRepoId { host: "h".into(), owner: login.clone(), name: key.clone() }),
                provider_id: Some("fake".into()),
            },
            &BranchNameOptions {
                template: Some(tpl),
                max_length: Some(max_length),
                separator: Some(sep),
                lowercase: Some(lowercase),
            },
        );
        prop_assert!(r.is_ok());
        let name = r.unwrap();
        let len = name.encode_utf16().count();
        prop_assert!(len > 0);
        let fallback_len = format!("issue-{number}").len();
        prop_assert!(len <= 8.max(max_length).max(fallback_len));
        let full = format!("refs/heads/{name}");
        prop_assert!(RefName::parse(&full).is_ok());
        prop_assert!(!name.starts_with('-'));
        prop_assert_ne!(name, "HEAD");
    }

    #[test]
    fn is_deterministic(tpl in template(), title in ".{0,60}") {
        let render = || render_branch_name(
            &issue(|i| { i.number = 7; i.key = "#7".into(); i.title.clone_from(&title); }),
            &BranchNameContext::default(),
            &BranchNameOptions { template: Some(tpl.clone()), ..BranchNameOptions::default() },
        );
        prop_assert_eq!(render().map_err(|e| e.code()), render().map_err(|e| e.code()));
    }
}

/// TS `fakeBranches`: records `create` and `checkout`, fails with `fail` when set.
#[derive(Default)]
struct FakeBranches {
    calls: Mutex<Vec<String>>,
    fail: Mutex<Option<AppError>>,
}

impl FakeBranches {
    fn calls(&self) -> Vec<String> {
        lock(&self.calls).clone()
    }
}

fn policy_name(p: CheckoutPolicy) -> &'static str {
    match p {
        CheckoutPolicy::Refuse => "refuse",
        CheckoutPolicy::Autostash => "autostash",
        CheckoutPolicy::Force => "force",
    }
}

impl BranchCommands for FakeBranches {
    fn create<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        name: &'a str,
        opts: &'a BranchCreateRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<BranchCreateResult>>> {
        lock(&self.calls).push(format!(
            "create {name} {}",
            opts.start_point.as_deref().unwrap_or("HEAD")
        ));
        let r = match lock(&self.fail).clone() {
            Some(e) => Err(e),
            None => Ok(CommandResult {
                op_id: "op".into(),
                value: BranchCreateResult {
                    ref_name: name.into(),
                    oid: "1".repeat(40),
                    previous: None,
                    upstream: None,
                },
                warnings: vec![],
                journal_entry_id: Some("j1".into()),
            }),
        };
        Box::pin(std::future::ready(r))
    }

    fn checkout<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        target: &'a str,
        opts: &'a CheckoutRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<CheckoutResult>>> {
        lock(&self.calls).push(format!(
            "checkout {target} -b {} {}",
            opts.create_branch.as_deref().unwrap_or(""),
            policy_name(opts.policy)
        ));
        let r = match lock(&self.fail).clone() {
            Some(e) => Err(e),
            None => {
                let b = opts.create_branch.clone().unwrap_or_else(|| target.into());
                Ok(CommandResult {
                    op_id: "op".into(),
                    value: CheckoutResult {
                        head: CheckoutHead {
                            kind: CheckoutHeadKind::Branch,
                            ref_name: Some(b.clone()),
                            oid: "1".repeat(40),
                        },
                        created: Some(b),
                        stash_left: None,
                    },
                    warnings: vec![],
                    journal_entry_id: None,
                })
            }
        };
        Box::pin(std::future::ready(r))
    }

    fn set_upstream<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        _branch: &'a str,
        _upstream: Option<&'a str>,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<SetUpstreamResult>>> {
        Box::pin(std::future::ready(Err(err(ErrorCode::Unsupported))))
    }
}

fn service(
    store: &Arc<InMemoryDocumentStore>,
) -> (
    Arc<FakeBranches>,
    Arc<DefaultTrackerService>,
    BranchFromIssue,
) {
    let branches = Arc::new(FakeBranches::default());
    let trackers = Arc::new(DefaultTrackerService::new(Arc::clone(store) as _));
    let b = BranchFromIssue::new(BranchFromIssueDeps {
        branches: Arc::clone(&branches) as _,
        trackers: Arc::clone(&trackers),
    });
    (branches, trackers, b)
}

fn req(f: impl FnOnce(&mut BranchFromIssueRequest)) -> BranchFromIssueRequest {
    let mut r = BranchFromIssueRequest::new(issue(|_| {}), repo(), "fake");
    f(&mut r);
    r
}

#[test]
fn creates_the_branch_and_links_it_to_the_issue() {
    let store = Arc::new(InMemoryDocumentStore::new());
    let (f, trackers, b) = service(&store);
    let session = fake_session(FakeSessionOptions::default());
    let r = must(block(b.create(
        &session,
        &req(|r| r.issue.labels = labels(&["bug"])),
        &RunOptions::default(),
    )));
    assert_eq!(r.branch, "fix/42-add-dark-mode");
    assert!(r.linked);
    assert_eq!(f.calls(), ["create fix/42-add-dark-mode HEAD"]);
    let links = must(block(
        trackers.links(session.id.as_str(), &CallOptions::default()),
    ));
    let l = &links["fix/42-add-dark-mode"];
    assert_eq!(l.number, 42);
    assert_eq!(l.key, "#42");
    assert_eq!(l.owner, "Acme");
}

#[test]
fn checkout_start_point_explicit_names_and_name() {
    let store = Arc::new(InMemoryDocumentStore::new());
    let (f, _, b) = service(&store);
    let s = fake_session(FakeSessionOptions::default());
    let o = RunOptions::default();
    must(block(b.create(
        &s,
        &req(|r| {
            r.checkout = Some(CheckoutPolicy::Autostash);
            r.start_point = Some("origin/main".into());
        }),
        &o,
    )));
    must(block(b.create(
        &s,
        &req(|r| {
            r.name = Some("my/branch".into());
            r.start_point = Some("main".into());
        }),
        &o,
    )));
    assert_eq!(
        f.calls(),
        [
            "checkout origin/main -b issue/42-add-dark-mode autostash",
            "create my/branch main"
        ]
    );
    must(block(b.create(
        &s,
        &req(|r| r.checkout = Some(CheckoutPolicy::Refuse)),
        &o,
    )));
    assert_eq!(
        f.calls()[2],
        "checkout HEAD -b issue/42-add-dark-mode refuse"
    );
    assert_eq!(
        must(b.name(&req(|r| {
            r.login = Some("ann".into());
            r.naming.template = Some("{login}/{number}".into());
        }))),
        "ann/42"
    );
}

#[test]
fn refuses_invalid_explicit_names_and_templates_branch_errors_pass_through() {
    let store = Arc::new(InMemoryDocumentStore::new());
    let (f, _, b) = service(&store);
    let s = fake_session(FakeSessionOptions::default());
    let o = RunOptions::default();
    for name in ["-evil", "a..b", "x y", ""] {
        assert_eq!(
            code_of(&block(b.create(
                &s,
                &req(|r| r.name = Some(name.into())),
                &o
            ))),
            ErrorCode::InvalidArgument,
            "{name}"
        );
    }
    assert_eq!(
        code_of(&block(b.create(
            &s,
            &req(|r| r.naming.template = Some("{bad}".into())),
            &o
        ))),
        ErrorCode::InvalidArgument
    );
    *lock(&f.fail) = Some(err(ErrorCode::PreconditionFailed));
    assert_eq!(
        code_of(&block(b.create(&s, &req(|_| {}), &o))),
        ErrorCode::PreconditionFailed
    );
    assert_eq!(f.calls().len(), 1);
}

#[test]
fn a_link_that_cannot_be_recorded_is_reported_the_branch_stays() {
    let store = Arc::new(InMemoryDocumentStore::new());
    let (_, _, b) = service(&store);
    store.fail_next(DocumentStoreOp::Write, ErrorCode::Io);
    let r = must(block(b.create(
        &fake_session(FakeSessionOptions::default()),
        &req(|_| {}),
        &RunOptions::from(CallOptions::with_cancel(CancellationToken::new())),
    )));
    assert!(!r.linked);
}
