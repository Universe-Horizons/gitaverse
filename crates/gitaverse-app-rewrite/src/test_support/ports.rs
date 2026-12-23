//! The ports of the fake repository (TS `FakeRepo.engine()`) and scriptable rewrite ports (TS
//! `fakePorts`).

use std::future::ready;
use std::path::Path;
use std::sync::Arc;

use gitaverse_domain::{
    Commit, CommitSummary, ConfigEntry, ConfigScope as DomainScope, HeadState, Oid, Ref, RefName,
    RefObjectType, RepoRelativePath, RepositoryInfo, RepositoryOperationState, Revspec, Signature,
    StashRef, TreeEntry, UntrackedMode, WorkingTreeStatus,
};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Result, ResultStream, StreamSummary,
};
use gitaverse_ports::{
    ApplyPatchOptions, BranchCreateOptions, BranchDeleteOptions, BranchPort, BranchRenameOptions,
    CheckoutOptions, CheckoutTarget, CherryPickOptions, CherryPickPort, CleanOptions,
    CommitLogPort, CommitQuery, CommitRefs, ConfigPort, ConfigScope, ConflictEntry, ConflictPort,
    ConflictSide, ConflictStages, ContainingRefKind, ExpectedOld, InitOptions, MergeOptions,
    MergeOutcome, MergePort, MergePreview, MergeToolCommand, MergeToolPort, MergeToolResult,
    PathSelection, PathSides, Pathspec, ReadTreeOptions, RebasePort, RebaseStartOptions,
    RefEnrichField, RefListOptions, RefUpdatePort, RefsPort, RepositoryDiscoveryPort, ResetMode,
    ResetOptions, ResetPort, SequenceOutcome, SequencerPort, SequencerState, StageReadOptions,
    StatusOptions, StatusPort, TagCreateOptions, TagPort, UpdatableRef, UpstreamOptions,
    WorkingTreePort, WriteTreeOptions,
};

use super::fake_error;
use super::fake_repo::{FakeHead, Model, Shared};
use crate::ports::RewritePorts;

fn done<'a, T: Send + 'a>(r: Result<T>) -> BoxFuture<'a, Result<T>> {
    Box::pin(ready(r))
}

fn unsupported<'a, T: Send + 'a>() -> BoxFuture<'a, Result<T>> {
    done(Err(fake_error(ErrorCode::Unsupported)))
}

fn unknown_rev() -> AppError {
    fake_error(ErrorCode::UnknownRevision)
}

fn sig() -> Signature {
    Signature {
        name: "A".to_owned(),
        email: "a@example.invalid".to_owned(),
        time: 1,
        offset_minutes: 0,
    }
}

fn oid(s: &str) -> Oid {
    Oid::parse(s).unwrap()
}

/// The commits of `range` in breadth-first order from its tip (TS `#search`).
fn search_order(m: &Model, range: &str, limit: usize) -> Result<Vec<CommitSummary>> {
    let parts: Vec<&str> = range.split("..").collect();
    let from = (parts.len() > 1).then(|| parts[0]);
    let tip = m
        .resolve(parts.last().copied().unwrap_or("HEAD"))
        .ok_or_else(unknown_rev)?;
    let exclude = from.map_or_else(Default::default, |f| {
        m.ancestors(&m.resolve(f).unwrap_or_default())
    });
    let mut order = Vec::new();
    let mut queue = std::collections::VecDeque::from([tip]);
    let mut seen = std::collections::HashSet::new();
    while let Some(o) = queue.pop_front() {
        if exclude.contains(&o) || !seen.insert(o.clone()) {
            continue;
        }
        if let Some(c) = m.commits.get(&o) {
            order.push(CommitSummary {
                oid: oid(&c.oid),
                parents: c.parents.iter().map(|p| oid(p)).collect(),
                author: sig(),
                committed: Some(sig().time),
                subject: c.subject.clone(),
            });
            queue.extend(c.parents.iter().cloned());
        }
    }
    order.truncate(limit);
    Ok(order)
}

/// The engine ports over the model.
pub(crate) struct FakePorts(pub(crate) Arc<Shared>);

impl FakePorts {
    fn with<T>(&self, method: &str, f: impl FnOnce(&mut Model) -> Result<T>) -> Result<T> {
        let mut m = self.0.model();
        if let Some(e) = m.fail(method) {
            return Err(e);
        }
        f(&mut m)
    }

    fn recorded<T>(
        &self,
        method: &str,
        detail: &str,
        f: impl FnOnce(&mut Model) -> Result<T>,
    ) -> Result<T> {
        let mut m = self.0.model();
        if let Some(e) = m.record(method, detail) {
            return Err(e);
        }
        f(&mut m)
    }

    fn commit_of(m: &Model, o: &str) -> Option<Commit> {
        let c = m.commits.get(o)?;
        Some(Commit {
            oid: oid(&c.oid),
            tree: oid(&c.tree),
            parents: c.parents.iter().map(|p| oid(p)).collect(),
            author: sig(),
            committer: sig(),
            subject: c.subject.clone(),
            body: String::new(),
            signature: None,
            trailers: None,
        })
    }

    fn ref_list(m: &Model, patterns: &[String]) -> Vec<Ref> {
        m.refs
            .iter()
            .filter(|(name, _)| {
                patterns.is_empty()
                    || patterns.iter().any(|p| {
                        *name == p
                            || name.starts_with(&if p.ends_with('/') {
                                p.clone()
                            } else {
                                format!("{p}/")
                            })
                    })
            })
            .map(|(name, o)| Ref {
                name: RefName::parse(name).unwrap(),
                oid: oid(o),
                object_type: RefObjectType::Commit,
                peeled: None,
                is_head: m.head.kind == gitaverse_domain::HeadKind::Branch
                    && m.head.ref_name.as_deref() == Some(name.as_str()),
                upstream: m.upstreams.get(name).map(|u| RefName::parse(u).unwrap()),
                upstream_remote: None,
                track: None,
                worktree_path: m.worktree_paths.get(name).cloned(),
                annotation: None,
                ahead_behind_head: None,
            })
            .collect()
    }
}

impl RepositoryDiscoveryPort for FakePorts {
    fn discover<'a>(
        &'a self,
        _path: &'a Path,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        done(Ok(self.0.info.clone()))
    }

    fn head<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        done(self.with("discovery.head", |m| Ok(m.head_state())))
    }

    fn operation_state<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryOperationState>> {
        done(self.with("discovery.operationState", |m| Ok(m.op.clone())))
    }

    fn init<'a>(
        &'a self,
        _path: &'a Path,
        _init: &'a InitOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<RepositoryInfo>> {
        unsupported()
    }
}

impl CommitLogPort for FakePorts {
    fn commit<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        o: &'a Oid,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Commit>> {
        done(self.with("log.commit", |m| {
            Self::commit_of(m, o.as_str()).ok_or_else(|| fake_error(ErrorCode::NotFound))
        }))
    }

    fn commits<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        oids: &'a [Oid],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Commit>>> {
        done(self.with("log.commits", |m| {
            oids.iter()
                .map(|o| {
                    Self::commit_of(m, o.as_str()).ok_or_else(|| fake_error(ErrorCode::NotFound))
                })
                .collect()
        }))
    }

    fn search(
        &self,
        _repo: &RepositoryInfo,
        query: &CommitQuery,
        opts: &CallOptions,
    ) -> ResultStream<CommitSummary> {
        let range = match &query.refs {
            Some(CommitRefs::Revs(revs)) => revs
                .first()
                .map_or_else(|| "HEAD".to_owned(), |r| r.as_str().to_owned()),
            _ => "HEAD".to_owned(),
        };
        let limit = query.limit.map_or(usize::MAX, |l| l as usize);
        let planned = self.0.model().fail("log.search");
        let order: Result<Vec<CommitSummary>> =
            planned.map_or_else(|| search_order(&self.0.model(), &range, limit), Err);
        ResultStream::with_cancel(
            move |push, token| async move {
                let commits = order?;
                let mut count = 0;
                for c in commits {
                    if token.is_cancelled() {
                        break;
                    }
                    push.push(c).await;
                    count += 1;
                }
                Ok(StreamSummary {
                    count,
                    partial: false,
                })
            },
            &opts.cancel,
        )
    }

    fn rev_parse<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rev: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        done(self.with("log.revParse", |m| {
            m.resolve(rev.as_str())
                .map(|o| oid(&o))
                .ok_or_else(unknown_rev)
        }))
    }

    fn merge_base<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<Oid>>> {
        done(self.with("log.mergeBase", |m| {
            let (Some(x), Some(y)) = (m.resolve(a.as_str()), m.resolve(b.as_str())) else {
                return Err(unknown_rev());
            };
            let ys = m.ancestors(&y);
            let mut queue = std::collections::VecDeque::from([x]);
            let mut seen = std::collections::HashSet::new();
            while let Some(o) = queue.pop_front() {
                if !seen.insert(o.clone()) {
                    continue;
                }
                if ys.contains(&o) {
                    return Ok(Some(oid(&o)));
                }
                if let Some(c) = m.commits.get(&o) {
                    queue.extend(c.parents.iter().cloned());
                }
            }
            Ok(None)
        }))
    }

    fn is_ancestor<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        a: &'a Revspec,
        b: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<bool>> {
        done(self.with("log.isAncestor", |m| {
            let (Some(x), Some(y)) = (m.resolve(a.as_str()), m.resolve(b.as_str())) else {
                return Err(unknown_rev());
            };
            Ok(m.ancestors(&y).contains(&x))
        }))
    }

    fn containing_refs<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        o: &'a Oid,
        _kind: ContainingRefKind,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RefName>>> {
        done(self.with("log.containingRefs", |m| {
            Ok(m.remote_contains
                .get(o.as_str())
                .map(|names| names.iter().map(|n| RefName::parse(n).unwrap()).collect())
                .unwrap_or_default())
        }))
    }
}

impl RefsPort for FakePorts {
    fn list<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        list: &'a RefListOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        done(self.with("refs.list", |m| Ok(Self::ref_list(m, &list.patterns))))
    }

    fn enrich<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _refs: &'a [RefName],
        _fields: &'a [RefEnrichField],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<Ref>>> {
        done(Ok(Vec::new()))
    }

    fn stashes<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<StashRef>>> {
        done(Ok(Vec::new()))
    }
}

impl StatusPort for FakePorts {
    fn status<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        status: &'a StatusOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<WorkingTreeStatus>> {
        done(self.with("status.status", |m| {
            let entries = match m.status_script.pop_front() {
                Some(scripted) => scripted,
                None if status.paths.is_empty() => m.status.clone(),
                None => m
                    .status
                    .iter()
                    .filter(|e| status.paths.iter().any(|p| p.path == e.path.as_str()))
                    .cloned()
                    .collect(),
            };
            Ok(WorkingTreeStatus {
                head: m.head_state(),
                upstream: None,
                entries,
                stash_count: None,
                operation: m.op.clone(),
                untracked_mode: UntrackedMode::All,
                truncated: false,
            })
        }))
    }
}

impl ConfigPort for FakePorts {
    fn list<'a>(
        &'a self,
        _repo: Option<&'a RepositoryInfo>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConfigEntry>>> {
        done(self.with("config.list", |m| Ok(m.config.clone())))
    }

    fn get<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Option<String>>> {
        let m = self.0.model();
        done(Ok(m
            .config
            .iter()
            .rev()
            .find(|e| e.key == key)
            .map(|e| e.value.clone())))
    }

    fn set<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        value: &'a str,
        _scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        done(self.recorded("config.set", &format!("{key}={value}"), |m| {
            m.config
                .retain(|e| !(e.key == key && e.scope == DomainScope::Local));
            m.config.push(ConfigEntry {
                key: key.to_owned(),
                value: value.to_owned(),
                scope: DomainScope::Local,
                origin: "file:.git/config".to_owned(),
            });
            Ok(())
        }))
    }

    fn unset<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        key: &'a str,
        _scope: ConfigScope,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        done(self.recorded("config.unset", key, |m| {
            m.config
                .retain(|e| !(e.key == key && e.scope == DomainScope::Local));
            Ok(())
        }))
    }
}

fn mode_name(mode: ResetMode) -> &'static str {
    match mode {
        ResetMode::Soft => "soft",
        ResetMode::Mixed => "mixed",
        ResetMode::Hard => "hard",
        ResetMode::Keep => "keep",
    }
}

impl ResetPort for FakePorts {
    fn reset<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        reset: &'a ResetOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let detail = format!("{} {}", mode_name(reset.mode), reset.target.as_str());
        done(self.recorded("reset", &detail, |m| {
            let t = m.resolve(reset.target.as_str()).ok_or_else(unknown_rev)?;
            m.move_head(&t);
            Ok(())
        }))
    }
}

impl BranchPort for FakePorts {
    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        create: &'a BranchCreateOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        let name = create.name.as_str().to_owned();
        done(self.recorded("branch.create", &name, |m| {
            if m.refs.contains_key(&name) {
                return Err(fake_error(ErrorCode::PreconditionFailed));
            }
            let start = create
                .start_point
                .as_ref()
                .map_or("HEAD", Revspec::as_str)
                .to_owned();
            let o = m.resolve(&start).ok_or_else(unknown_rev)?;
            m.refs.insert(name.clone(), o.clone());
            if create.checkout {
                m.head = FakeHead {
                    kind: gitaverse_domain::HeadKind::Branch,
                    ref_name: Some(name.clone()),
                    oid: Some(o),
                };
            }
            Ok(Self::ref_list(m, std::slice::from_ref(&name)).remove(0))
        }))
    }

    fn delete<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        delete: &'a BranchDeleteOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let name = delete.name.as_str().to_owned();
        done(self.recorded("branch.delete", &name, |m| {
            m.refs
                .remove(&name)
                .map(|_| ())
                .ok_or_else(|| fake_error(ErrorCode::NotFound))
        }))
    }

    fn rename<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rename: &'a BranchRenameOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        unsupported()
    }

    fn checkout<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        checkout: &'a CheckoutOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<HeadState>> {
        let target = match &checkout.target {
            CheckoutTarget::Rev(r) => r.as_str().to_owned(),
            CheckoutTarget::Ref(r) => r.as_str().to_owned(),
        };
        let detail = format!("{target}{}", if checkout.detach { " --detach" } else { "" });
        done(self.recorded("checkout", &detail, |m| {
            let is_branch = m.refs.contains_key(&target) && target.starts_with("refs/heads/");
            let o = m.resolve(&target).ok_or_else(unknown_rev)?;
            m.head = if is_branch && !checkout.detach {
                FakeHead {
                    kind: gitaverse_domain::HeadKind::Branch,
                    ref_name: Some(target.clone()),
                    oid: Some(o.clone()),
                }
            } else {
                FakeHead {
                    kind: gitaverse_domain::HeadKind::Detached,
                    ref_name: None,
                    oid: Some(o.clone()),
                }
            };
            let tree = m
                .commits
                .get(&o)
                .map(|c| c.tree.clone())
                .unwrap_or_default();
            m.index = Some(tree);
            Ok(m.head_state())
        }))
    }

    fn set_upstream<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _upstream: &'a UpstreamOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }
}

impl TagPort for FakePorts {
    fn create<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        create: &'a TagCreateOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Ref>> {
        let name = create.name.as_str().to_owned();
        done(self.recorded("tag.create", &name, |m| {
            if m.refs.contains_key(&name) {
                return Err(fake_error(ErrorCode::PreconditionFailed));
            }
            let target = create
                .target
                .as_ref()
                .map_or("HEAD", Revspec::as_str)
                .to_owned();
            let o = m.resolve(&target).ok_or_else(unknown_rev)?;
            m.refs.insert(name.clone(), o);
            Ok(Self::ref_list(m, std::slice::from_ref(&name)).remove(0))
        }))
    }

    fn delete<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _name: &'a RefName,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }
}

impl RefUpdatePort for FakePorts {
    fn update<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        name: &'a UpdatableRef,
        new_oid: &'a Oid,
        expected_old: &'a ExpectedOld,
        _reason: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let r = name.as_str().to_owned();
        let detail = format!("{r} {}", new_oid.as_str());
        done(self.recorded("update-ref", &detail, |m| {
            let have = if r == "HEAD" {
                m.head.oid.clone()
            } else {
                m.refs.get(&r).cloned()
            };
            let ok = match expected_old {
                ExpectedOld::Unconditional => true,
                ExpectedOld::MustNotExist => have.is_none(),
                ExpectedOld::Oid(o) => have.as_deref() == Some(o.as_str()),
            };
            if !ok {
                return Err(fake_error(ErrorCode::PreconditionFailed));
            }
            if r == "HEAD" {
                m.head.oid = Some(new_oid.as_str().to_owned());
            } else {
                m.refs.insert(r.clone(), new_oid.as_str().to_owned());
            }
            Ok(())
        }))
    }

    fn delete<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        name: &'a RefName,
        expected_old: Option<&'a Oid>,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let r = name.as_str().to_owned();
        done(self.recorded("delete-ref", &r, |m| {
            if let Some(o) = expected_old
                && m.refs.get(&r).map(String::as_str) != Some(o.as_str())
            {
                return Err(fake_error(ErrorCode::PreconditionFailed));
            }
            m.refs.remove(&r);
            Ok(())
        }))
    }

    fn symbolic_update<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _name: &'a UpdatableRef,
        _target: &'a RefName,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn write_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _write: &'a WriteTreeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        done(self.with("write-tree", |m| {
            m.index
                .as_deref()
                .map(oid)
                .ok_or_else(|| fake_error(ErrorCode::Conflict))
        }))
    }

    fn read_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        treeish: &'a Revspec,
        read: &'a ReadTreeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        let tree = treeish.as_str().to_owned();
        let detail = format!("{}{tree}", if read.reset { "--reset " } else { "" });
        done(self.recorded("read-tree", &detail, |m| {
            let next = if tree == "HEAD" {
                let head = m.head.oid.clone().unwrap_or_default();
                m.commits
                    .get(&head)
                    .map(|c| c.tree.clone())
                    .unwrap_or_default()
            } else {
                tree.clone()
            };
            m.index = Some(next);
            Ok(())
        }))
    }

    fn commit_tree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _tree: &'a Oid,
        _parents: &'a [Oid],
        _message: &'a str,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn mktree<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _entries: &'a [TreeEntry],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn hash_object<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _data: &'a [u8],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Oid>> {
        unsupported()
    }

    fn update_index_refresh<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        done(Ok(()))
    }
}

fn joined(paths: &[Pathspec]) -> String {
    paths
        .iter()
        .map(|p| p.path.as_str())
        .collect::<Vec<_>>()
        .join(",")
}

impl WorkingTreePort for FakePorts {
    fn stage<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: &'a PathSelection,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn unstage<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: &'a PathSelection,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn apply_patch<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _patch: &'a str,
        _apply: &'a ApplyPatchOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn discard<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: &'a [Pathspec],
        _sides: &'a PathSides,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        done(self.recorded("discard", &joined(paths), |_| Ok(())))
    }

    fn clean<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: Option<&'a [Pathspec]>,
        _clean: &'a CleanOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<RepoRelativePath>>> {
        let detail = joined(paths.unwrap_or_default());
        done(self.recorded("clean", &detail, |_| Ok(Vec::new())))
    }

    fn restore<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _rev: &'a Revspec,
        _paths: &'a [Pathspec],
        _sides: &'a PathSides,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }

    fn remove_from_index<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _paths: &'a [Pathspec],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        unsupported()
    }
}

/// `MergePort::merge` of the scripted ports.
pub(crate) type MergeFn = Arc<dyn Fn(&MergeOptions) -> Result<MergeOutcome> + Send + Sync>;
/// `MergePort::preview`.
pub(crate) type PreviewFn =
    Arc<dyn Fn(Option<&Revspec>, &Revspec, &Revspec) -> Result<MergePreview> + Send + Sync>;
/// `RebasePort::start`.
pub(crate) type StartFn = Arc<dyn Fn(&RebaseStartOptions) -> Result<SequenceOutcome> + Send + Sync>;
/// `CherryPickPort::pick`.
pub(crate) type PickFn = Arc<dyn Fn(&CherryPickOptions) -> Result<SequenceOutcome> + Send + Sync>;
/// `SequencerPort::state`.
pub(crate) type StateFn = Arc<dyn Fn() -> Result<SequencerState> + Send + Sync>;
/// `SequencerPort::continue_operation` / `skip`.
pub(crate) type StepFn = Arc<dyn Fn() -> Result<SequenceOutcome> + Send + Sync>;
/// `SequencerPort::abort`.
pub(crate) type AbortFn = Arc<dyn Fn() -> Result<()> + Send + Sync>;
/// `ConflictPort::list`.
pub(crate) type ListFn = Arc<dyn Fn() -> Result<Vec<ConflictEntry>> + Send + Sync>;
/// `ConflictPort::stages`.
pub(crate) type StagesFn = Arc<dyn Fn(&RepoRelativePath) -> Result<ConflictStages> + Send + Sync>;
/// `ConflictPort::take_side`.
pub(crate) type TakeSideFn =
    Arc<dyn Fn(&[RepoRelativePath], ConflictSide) -> Result<()> + Send + Sync>;
/// `ConflictPort::mark_resolved`.
pub(crate) type MarkFn = Arc<dyn Fn(&[RepoRelativePath]) -> Result<()> + Send + Sync>;
/// `MergeToolPort::launch`.
pub(crate) type LaunchFn =
    Arc<dyn Fn(&RepoRelativePath, &MergeToolCommand) -> Result<MergeToolResult> + Send + Sync>;

/// Rewrite ports whose methods answer `Unsupported` unless scripted (TS `fakePorts`).
#[derive(Clone, Default)]
pub(crate) struct PortsBuilder {
    merge: Option<MergeFn>,
    preview: Option<PreviewFn>,
    start: Option<StartFn>,
    pick: Option<PickFn>,
    state: Option<StateFn>,
    continue_op: Option<StepFn>,
    skip: Option<StepFn>,
    abort: Option<AbortFn>,
    list: Option<ListFn>,
    stages: Option<StagesFn>,
    take_side: Option<TakeSideFn>,
    mark: Option<MarkFn>,
    launch: Option<LaunchFn>,
}

macro_rules! setter {
    ($name:ident, $field:ident, $ty:ty, $($arg:ty),*) => {
        pub(crate) fn $name(
            mut self,
            f: impl Fn($($arg),*) -> $ty + Send + Sync + 'static,
        ) -> Self {
            self.$field = Some(Arc::new(f));
            self
        }
    };
}

impl PortsBuilder {
    setter!(merge, merge, Result<MergeOutcome>, &MergeOptions);
    setter!(
        preview,
        preview,
        Result<MergePreview>,
        Option<&Revspec>,
        &Revspec,
        &Revspec
    );
    setter!(start, start, Result<SequenceOutcome>, &RebaseStartOptions);
    setter!(pick, pick, Result<SequenceOutcome>, &CherryPickOptions);
    setter!(state, state, Result<SequencerState>,);
    setter!(continue_op, continue_op, Result<SequenceOutcome>,);
    setter!(skip, skip, Result<SequenceOutcome>,);
    setter!(abort, abort, Result<()>,);
    setter!(list, list, Result<Vec<ConflictEntry>>,);
    setter!(stages, stages, Result<ConflictStages>, &RepoRelativePath);
    setter!(
        take_side,
        take_side,
        Result<()>,
        &[RepoRelativePath],
        ConflictSide
    );
    setter!(mark, mark, Result<()>, &[RepoRelativePath]);
    setter!(
        launch,
        launch,
        Result<MergeToolResult>,
        &RepoRelativePath,
        &MergeToolCommand
    );

    /// The ports.
    pub(crate) fn build(self) -> RewritePorts {
        let has_tool = self.launch.is_some();
        let s = Arc::new(Scripted(self));
        RewritePorts {
            merge: s.clone(),
            rebase: s.clone(),
            cherry_pick: s.clone(),
            sequencer: s.clone(),
            conflicts: s.clone(),
            merge_tool: has_tool.then_some(s as Arc<dyn MergeToolPort>),
        }
    }
}

/// Rewrite ports that are all `Unsupported` (TS `fakePorts()`).
pub(crate) fn fake_ports() -> RewritePorts {
    PortsBuilder::default().build()
}

struct Scripted(PortsBuilder);

impl MergePort for Scripted {
    fn merge<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        merge: &'a MergeOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeOutcome>> {
        self.0
            .merge
            .as_ref()
            .map_or_else(unsupported, |f| done(f(merge)))
    }

    fn preview<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        base: Option<&'a Revspec>,
        ours: &'a Revspec,
        theirs: &'a Revspec,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergePreview>> {
        self.0
            .preview
            .as_ref()
            .map_or_else(unsupported, |f| done(f(base, ours, theirs)))
    }
}

impl RebasePort for Scripted {
    fn start<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        rebase: &'a RebaseStartOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        self.0
            .start
            .as_ref()
            .map_or_else(unsupported, |f| done(f(rebase)))
    }
}

impl CherryPickPort for Scripted {
    fn pick<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        pick: &'a CherryPickOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        self.0
            .pick
            .as_ref()
            .map_or_else(unsupported, |f| done(f(pick)))
    }
}

impl SequencerPort for Scripted {
    fn state<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequencerState>> {
        self.0
            .state
            .as_ref()
            .map_or_else(unsupported, |f| done(f()))
    }

    fn continue_operation<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        self.0
            .continue_op
            .as_ref()
            .map_or_else(unsupported, |f| done(f()))
    }

    fn skip<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<SequenceOutcome>> {
        self.0.skip.as_ref().map_or_else(unsupported, |f| done(f()))
    }

    fn abort<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.0
            .abort
            .as_ref()
            .map_or_else(unsupported, |f| done(f()))
    }
}

impl ConflictPort for Scripted {
    fn list<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<Vec<ConflictEntry>>> {
        self.0.list.as_ref().map_or_else(unsupported, |f| done(f()))
    }

    fn stages<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        _read: &'a StageReadOptions,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<ConflictStages>> {
        self.0
            .stages
            .as_ref()
            .map_or_else(unsupported, |f| done(f(path)))
    }

    fn take_side<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: &'a [RepoRelativePath],
        side: ConflictSide,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.0
            .take_side
            .as_ref()
            .map_or_else(unsupported, |f| done(f(paths, side)))
    }

    fn mark_resolved<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        paths: &'a [RepoRelativePath],
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<()>> {
        self.0
            .mark
            .as_ref()
            .map_or_else(unsupported, |f| done(f(paths)))
    }
}

impl MergeToolPort for Scripted {
    fn launch<'a>(
        &'a self,
        _repo: &'a RepositoryInfo,
        path: &'a RepoRelativePath,
        tool: &'a MergeToolCommand,
        _opts: &'a CallOptions,
    ) -> BoxFuture<'a, Result<MergeToolResult>> {
        self.0
            .launch
            .as_ref()
            .map_or_else(unsupported, |f| done(f(path, tool)))
    }
}
