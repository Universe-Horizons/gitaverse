//! Port of `integrations/__fixtures__/fake-repo.ts`: `FakeRepo`, the remote, fetch, branch and
//! worktree facades PR checkout uses, over an in-memory ref list, with a call log and failure
//! injection. Remote branches appear on fetch from `server_branches` (what each remote URL
//! would serve).

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use gitaverse_app_commands::{CommandResult, RunOptions};
use gitaverse_app_integrations::{
    BranchCommands, PullRequestServiceDeps, RemoteCommands, RemoteLister, RemoteMatcher,
    WorktreeCommands,
};
use gitaverse_app_local::{
    BranchCreateRequest, BranchCreateResult, CheckoutHead, CheckoutHeadKind, CheckoutPolicy,
    CheckoutRequest, CheckoutResult, SetUpstreamResult, WorktreeAddRequest, WorktreeAddResult,
};
use gitaverse_app_remote::{
    FetchCallOptions, FetchOutcome, FetchRequest, RemoteAddRequest, RemoteFetcher,
};
use gitaverse_app_session::RepositorySession;
use gitaverse_domain::{Ref, RefName};
use gitaverse_kernel::{AppError, BoxFuture, CallOptions, ErrorCode, Message, Result};
use gitaverse_ports::{FetchRemotes, RefChange, RefChangeKind, Remote};

use super::fakes::{
    FakeSessionOptions, SharedRefs, branch_ref, fake_session, lock, oid_of, plain_ref,
};

static ENTRIES: AtomicUsize = AtomicUsize::new(0);

fn result<T>(value: T) -> CommandResult<T> {
    let n = ENTRIES.fetch_add(1, Ordering::SeqCst) + 1;
    CommandResult {
        op_id: "op".to_owned(),
        value,
        warnings: Vec::new(),
        journal_entry_id: Some(format!("j-{n}")),
    }
}

fn error(code: ErrorCode, text: &'static str) -> AppError {
    AppError::new(code, Message::new("k", text))
}

#[derive(Default)]
pub struct RepoState {
    pub remotes: Vec<Remote>,
    /// URL → branches the server has (name, sha character).
    pub server_branches: HashMap<String, Vec<(String, String)>>,
    pub calls: Vec<String>,
    pub fail: HashMap<String, AppError>,
    pub dirty: bool,
    pub list_error: Option<AppError>,
}

/// In-memory repository with remotes. Clones share the repository.
#[derive(Clone)]
pub struct FakeRepo {
    pub refs: SharedRefs,
    state: Arc<Mutex<RepoState>>,
    pub session: Arc<RepositorySession>,
}

impl FakeRepo {
    pub fn new() -> Self {
        Self::with_worktree(Some("/work/repo"))
    }

    /// A repository whose session has `worktree` (`None`: bare).
    pub fn with_worktree(worktree: Option<&str>) -> Self {
        let refs = SharedRefs::default();
        let session = fake_session(FakeSessionOptions {
            worktree: worktree.map(str::to_owned),
            refs: Arc::clone(&refs),
            ..FakeSessionOptions::default()
        });
        Self {
            refs,
            state: Arc::default(),
            session,
        }
    }

    pub fn state(&self) -> MutexGuard<'_, RepoState> {
        lock(&self.state)
    }

    pub fn add_remote(&self, name: &str, url: &str) -> &Self {
        self.state().remotes.push(Remote {
            name: name.to_owned(),
            fetch_url: Some(url.to_owned()),
            push_urls: vec![url.to_owned()],
            fetch_refspecs: Vec::new(),
            credentials_in_url: false,
        });
        self
    }

    pub fn add_branch(&self, name: &str, upstream: Option<&str>) -> &Self {
        lock(&self.refs).push(branch_ref(name, upstream, "1"));
        self
    }

    pub fn set_server_branches(&self, url: &str, branches: &[(&str, &str)]) {
        self.state().server_branches.insert(
            url.to_owned(),
            branches
                .iter()
                .map(|(b, c)| ((*b).to_owned(), (*c).to_owned()))
                .collect(),
        );
    }

    pub fn fail(&self, op: &str, e: AppError) {
        self.state().fail.insert(op.to_owned(), e);
    }

    pub fn calls(&self) -> Vec<String> {
        self.state().calls.clone()
    }

    pub fn remote_names(&self) -> Vec<String> {
        self.state()
            .remotes
            .iter()
            .map(|r| r.name.clone())
            .collect()
    }

    pub fn has(&self, name: &str) -> bool {
        lock(&self.refs).iter().any(|r| r.name.as_str() == name)
    }

    pub fn find(&self, name: &str) -> Option<Ref> {
        lock(&self.refs)
            .iter()
            .find(|r| r.name.as_str() == name)
            .cloned()
    }

    fn failure(&self, op: &str) -> Result<()> {
        match self.state().fail.remove(op) {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }

    fn log(&self, call: String) {
        self.state().calls.push(call);
    }

    /// The PR service's dependencies around `matcher`.
    pub fn pr_deps(&self, matcher: Arc<RemoteMatcher>) -> PullRequestServiceDeps {
        let me = Arc::new(self.clone());
        PullRequestServiceDeps {
            matcher,
            remotes: Arc::clone(&me) as Arc<dyn RemoteCommands>,
            fetch: Arc::clone(&me) as Arc<dyn RemoteFetcher>,
            branches: Arc::clone(&me) as Arc<dyn BranchCommands>,
            worktrees: me as Arc<dyn WorktreeCommands>,
            ref_fetcher: None,
        }
    }

    /// The remote lister of the matcher.
    pub fn lister(&self) -> Arc<dyn RemoteLister> {
        Arc::new(self.clone())
    }
}

impl RemoteLister for FakeRepo {
    fn list<'a>(
        &'a self,
        _session: &'a RepositorySession,
        _o: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Remote>>> {
        let r = self.failure("list").map(|()| self.state().remotes.clone());
        Box::pin(std::future::ready(r))
    }
}

impl RemoteCommands for FakeRepo {
    fn add<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        req: &'a RemoteAddRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<Remote>>> {
        Box::pin(async move {
            self.log(format!("remote add {} {}", req.name, req.url));
            self.failure("add")?;
            if self.state().remotes.iter().any(|r| r.name == req.name) {
                return Err(error(ErrorCode::PreconditionFailed, "exists"));
            }
            self.add_remote(&req.name, &req.url);
            let r = self.state().remotes.last().cloned().unwrap();
            Ok(result(r))
        })
    }

    fn remove<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        name: &'a str,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            self.log(format!("remote remove {name}"));
            self.state().remotes.retain(|r| r.name != name);
            let prefix = format!("refs/remotes/{name}/");
            lock(&self.refs).retain(|r| !r.name.as_str().starts_with(&prefix));
            Ok(())
        })
    }
}

impl RemoteFetcher for FakeRepo {
    fn fetch<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        req: &'a FetchRequest,
        _o: &'a FetchCallOptions,
    ) -> BoxFuture<'a, Result<FetchOutcome>> {
        Box::pin(async move {
            let names = match &req.remotes {
                Some(FetchRemotes::Names(n)) => n.clone(),
                _ => Vec::new(),
            };
            self.log(format!("fetch {}", names.join(",")));
            self.failure("fetch")?;
            let mut created = Vec::new();
            for name in &names {
                let url = self
                    .state()
                    .remotes
                    .iter()
                    .find(|r| &r.name == name)
                    .and_then(|r| r.fetch_url.clone());
                let Some(url) = url else {
                    return Err(error(ErrorCode::NotFound, "no remote"));
                };
                let branches = self
                    .state()
                    .server_branches
                    .get(&url)
                    .cloned()
                    .unwrap_or_default();
                for (b, c) in branches {
                    let full = format!("refs/remotes/{name}/{b}");
                    if self.has(&full) {
                        continue;
                    }
                    lock(&self.refs).push(plain_ref(&full, &c, None));
                    created.push(full);
                }
            }
            Ok(FetchOutcome {
                remotes: FetchRemotes::Names(names),
                journal_entry_id: (!created.is_empty()).then(|| "j-fetch".to_owned()),
                updates: created
                    .into_iter()
                    .map(|r| RefChange {
                        ref_name: r,
                        kind: RefChangeKind::Created,
                        from: None,
                        to: Some(oid_of("2")),
                    })
                    .collect(),
                warnings: Vec::new(),
            })
        })
    }
}

fn policy_name(p: CheckoutPolicy) -> &'static str {
    match p {
        CheckoutPolicy::Refuse => "refuse",
        CheckoutPolicy::Autostash => "autostash",
        CheckoutPolicy::Force => "force",
    }
}

impl BranchCommands for FakeRepo {
    fn create<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        name: &'a str,
        _opts: &'a BranchCreateRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<BranchCreateResult>>> {
        Box::pin(async move {
            self.log(format!("create {name}"));
            self.failure("create")?;
            self.add_branch(name, None);
            Ok(result(BranchCreateResult {
                ref_name: format!("refs/heads/{name}"),
                oid: "1".repeat(40),
                previous: None,
                upstream: None,
            }))
        })
    }

    fn checkout<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        target: &'a str,
        opts: &'a CheckoutRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<CheckoutResult>>> {
        Box::pin(async move {
            let create = opts
                .create_branch
                .as_ref()
                .map(|b| format!(" -b {b}"))
                .unwrap_or_default();
            self.log(format!(
                "checkout {target}{create} {}",
                policy_name(opts.policy)
            ));
            self.failure("checkout")?;
            if self.state().dirty && opts.policy == CheckoutPolicy::Refuse {
                return Err(error(ErrorCode::UnstagedChanges, "dirty"));
            }
            if let Some(b) = &opts.create_branch {
                self.add_branch(b, None);
            }
            let branch = opts
                .create_branch
                .clone()
                .unwrap_or_else(|| target.to_owned());
            Ok(result(CheckoutResult {
                head: CheckoutHead {
                    kind: CheckoutHeadKind::Branch,
                    ref_name: Some(format!("refs/heads/{branch}")),
                    oid: "1".repeat(40),
                },
                created: opts.create_branch.clone(),
                stash_left: None,
            }))
        })
    }

    fn set_upstream<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        branch: &'a str,
        upstream: Option<&'a str>,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<SetUpstreamResult>>> {
        Box::pin(async move {
            self.log(format!("upstream {branch} {}", upstream.unwrap_or("-")));
            self.failure("upstream")?;
            let full = format!("refs/heads/{branch}");
            if let Some(up) = upstream {
                for r in lock(&self.refs)
                    .iter_mut()
                    .filter(|r| r.name.as_str() == full)
                {
                    r.upstream = Some(RefName::parse(&format!("refs/remotes/{up}")).unwrap());
                    r.upstream_remote = Some(up.split('/').next().unwrap_or("").to_owned());
                }
            }
            Ok(result(SetUpstreamResult {
                branch: full,
                previous: None,
                upstream: upstream.map(str::to_owned),
            }))
        })
    }
}

impl WorktreeCommands for FakeRepo {
    fn add<'a>(
        &'a self,
        _session: &'a Arc<RepositorySession>,
        opts: &'a WorktreeAddRequest,
        _o: &'a RunOptions,
    ) -> BoxFuture<'a, Result<CommandResult<WorktreeAddResult>>> {
        Box::pin(async move {
            let branch = opts
                .branch
                .as_ref()
                .map(|b| format!(" {b}"))
                .unwrap_or_default();
            let new_branch = opts
                .new_branch
                .as_ref()
                .map(|b| format!(" -b {b} {}", opts.commitish.clone().unwrap_or_default()))
                .unwrap_or_default();
            self.log(format!("worktree add {}{branch}{new_branch}", opts.path));
            self.failure("worktree")?;
            if let Some(b) = &opts.new_branch {
                self.add_branch(b, None);
            }
            Ok(result(WorktreeAddResult {
                path: opts.path.clone(),
                head: None,
                branch: opts.branch.clone().or_else(|| opts.new_branch.clone()),
                created_branch: opts.new_branch.clone(),
                problem: None,
            }))
        })
    }
}
