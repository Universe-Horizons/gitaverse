//! Remote management commands (F-079): `remote.add`, `remote.remove`, `remote.rename`,
//! `remote.setUrl`. Configuration writes (`queued-only`), undoable with compare-and-swap custom
//! steps; an undo that finds the state it would produce accepts it (idempotent). Port of
//! `remote/handlers/remote-config.ts`.

use std::sync::Arc;

use gitaverse_app_commands::{
    AllowDuringOperation, CancellationClass, CommandCategory, CommandContext, CommandHandler,
    ParamIssue, RefsTouched, RepoSnapshot, Warning,
};
use gitaverse_domain::{ChangeArea, ConfigScope as EntryScope, RefName};
use gitaverse_kernel::{
    AppError, BoxFuture, CallOptions, ErrorCode, Message, REDACTED, Result, redact,
};
use gitaverse_ports::{
    ConfigScope, ExpectedOld, Pathspec, RefListOptions, Remote, RemoteAddOptions, RemotePort,
    RemoteSetUrlOptions, UpdatableRef, UpstreamOptions,
};

use super::RemoteHandlerDeps;
use crate::support::{
    is_valid_remote_name, oid, ref_name, remote_error, undo_conflict, url_problem,
};
use crate::types::{
    PreviousUrl, RemoteAddParams, RemoteRemoveParams, RemoteRemoveResult, RemoteRenameParams,
    RemoteSetUrlParams, RemoteSetUrlResult, RemovedRef, RemovedUpstream,
};

/// Whether `url` embeds userinfo (`scheme://user[:pass]@host`, never journaled): a scheme
/// (`[A-Za-z][A-Za-z0-9+.-]*`), `://`, then an `@` before any `/`, `?`, `#` or white space.
pub(crate) fn has_userinfo(url: &str) -> bool {
    let Some((scheme, rest)) = url.split_once("://") else {
        return false;
    };
    let mut chars = scheme.chars();
    let scheme_ok = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    if !scheme_ok {
        return false;
    }
    for c in rest.chars() {
        if c == '@' {
            return true;
        }
        if matches!(c, '/' | '?' | '#') || crate::support::js_is_space(c) {
            return false;
        }
    }
    false
}

/// `r` with every URL passed through redaction (results are journaled).
fn safe_remote(r: Remote) -> Remote {
    let clean = |u: &str| redact(u).into_owned();
    Remote {
        fetch_url: r.fetch_url.as_deref().map(clean),
        push_urls: r.push_urls.iter().map(|u| clean(u)).collect(),
        ..r
    }
}

/// The remote `name` (URLs redacted), or `None`.
async fn find_remote(
    remote: &Arc<dyn RemotePort>,
    ctx: &CommandContext,
    name: &str,
) -> Result<Option<Remote>> {
    let listed = remote.list(ctx.info(), &ctx.call_options()).await?;
    Ok(listed.into_iter().find(|r| r.name == name).map(safe_remote))
}

fn remote_name_issue(field: &str, name: &str, issues: &mut Vec<ParamIssue>) {
    if !is_valid_remote_name(name) {
        issues.push(ParamIssue::new(
            field,
            "a remote name (no \"/\", whitespace or leading \"-\")",
        ));
    }
}

/// URLs given to git: no control characters, no leading `-`, no embedded credentials.
fn remote_url_issue(url: &str, issues: &mut Vec<ParamIssue>) {
    if let Some(why) = url_problem(url) {
        issues.push(ParamIssue::new("url", why));
    } else if has_userinfo(url) {
        issues.push(ParamIssue::new(
            "url",
            "credentials in URLs are never stored; git asks for them",
        ));
    }
}

fn not_found(name: &str) -> AppError {
    remote_error(
        ErrorCode::NotFound,
        "remote.remote.notFound",
        "There is no remote named {name}.",
    )
    .with_detail("name", name)
}

fn exists(name: &str) -> AppError {
    remote_error(
        ErrorCode::PreconditionFailed,
        "remote.remote.exists",
        "A remote named {name} already exists.",
    )
    .with_detail("name", name)
    .with_detail("reason", "alreadyExists")
}

fn conflict(name: &str) -> AppError {
    undo_conflict("remote", &[("name", name.into())])
}

/// Which URL key of a remote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum UrlVariable {
    Url,
    PushUrl,
}

impl UrlVariable {
    fn of(push: bool) -> Self {
        if push { Self::PushUrl } else { Self::Url }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Url => "url",
            Self::PushUrl => "pushurl",
        }
    }
}

/// The first local value of `remote.<name>.<variable>` (git's `set-url` replaces the first
/// one), or `None`. Section and variable names compare case-insensitively, the remote name
/// exactly.
async fn first_remote_value(
    ctx: &CommandContext,
    name: &str,
    variable: UrlVariable,
) -> Result<Option<String>> {
    const PREFIX: &str = "remote.";
    let listed = ctx
        .engine
        .config
        .list(Some(ctx.info()), &ctx.call_options())
        .await?;
    for e in listed {
        if !matches!(e.scope, EntryScope::Local | EntryScope::Worktree) {
            continue;
        }
        let k = e.key.as_str();
        if !k
            .get(..PREFIX.len())
            .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
        {
            continue;
        }
        let Some(dot) = k.rfind('.') else {
            continue;
        };
        if k.get(PREFIX.len()..dot) != Some(name) {
            continue;
        }
        if k.get(dot + 1..)
            .is_some_and(|v| v.eq_ignore_ascii_case(variable.as_str()))
        {
            return Ok(Some(e.value));
        }
    }
    Ok(None)
}

fn no_refs() -> RefsTouched {
    RefsTouched::Names(Vec::new())
}

/// Members every remote management handler shares (TS `base`).
macro_rules! remote_config_base {
    () => {
        fn category(&self) -> CommandCategory {
            CommandCategory::Local
        }

        fn undoable(&self) -> bool {
            true
        }

        fn cancellable(&self) -> CancellationClass {
            CancellationClass::QueuedOnly
        }

        fn allow_during_operation(&self) -> AllowDuringOperation {
            // Configuration only: harmless while a merge or rebase is stopped.
            AllowDuringOperation::Any
        }

        fn refs_touched(&self, _p: &Self::Params) -> RefsTouched {
            no_refs()
        }

        fn discards_worktree(&self, _p: &Self::Params) -> Option<Vec<Pathspec>> {
            None
        }

        fn has_undo(&self) -> bool {
            true
        }

        fn has_redo(&self) -> bool {
            true
        }
    };
}

// --- remote.add ----------------------------------------------------------------------------------

/// `remote.add`.
pub(crate) struct RemoteAddHandler {
    deps: RemoteHandlerDeps,
}

impl RemoteAddHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }

    async fn add(&self, ctx: &CommandContext, p: &RemoteAddParams) -> Result<Remote> {
        let added = self
            .deps
            .remote
            .add(
                ctx.info(),
                &RemoteAddOptions {
                    name: p.name.clone(),
                    url: p.url.clone(),
                    no_tags: p.no_tags,
                },
                &ctx.call_options(),
            )
            .await?;
        Ok(safe_remote(added))
    }
}

impl CommandHandler for RemoteAddHandler {
    type Params = RemoteAddParams;
    type Output = Remote;

    remote_config_base!();

    fn command_type(&self) -> &'static str {
        "remote.add"
    }

    fn validate(&self, p: &RemoteAddParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_name_issue("name", &p.name, &mut issues);
        remote_url_issue(&p.url, &mut issues);
        issues
    }

    fn describe(&self, p: &RemoteAddParams) -> Message {
        Message::new("remote.cmd.add", "Add remote {name}").with_param("name", p.name.as_str())
    }

    fn touches(&self, _p: &RemoteAddParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config]
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteAddParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            match find_remote(&self.deps.remote, ctx, &p.name).await? {
                None => Ok(Vec::new()),
                Some(_) => Err(exists(&p.name)),
            }
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteAddParams,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(self.add(ctx, p))
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteAddParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a Remote,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            let Some(found) = find_remote(&self.deps.remote, ctx, &p.name).await? else {
                return Ok(());
            };
            if found.fetch_url != result.fetch_url {
                return Err(conflict(&p.name));
            }
            self.deps
                .remote
                .remove(ctx.info(), &p.name, &ctx.call_options())
                .await
        })
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteAddParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a Remote,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(async move {
            if let Some(found) = find_remote(&self.deps.remote, ctx, &p.name).await? {
                return if found.fetch_url == result.fetch_url {
                    Ok(found)
                } else {
                    Err(conflict(&p.name))
                };
            }
            self.add(ctx, p).await
        })
    }
}

// --- remote.remove -------------------------------------------------------------------------------

/// The default fetch refspec git writes for `remote add <name>`.
fn default_refspec(name: &str) -> String {
    format!("+refs/heads/*:refs/remotes/{name}/*")
}

async fn remove_remote(
    deps: &RemoteHandlerDeps,
    ctx: &CommandContext,
    p: &RemoteRemoveParams,
) -> Result<RemoteRemoveResult> {
    let info = ctx.info();
    let o = ctx.call_options();
    let found = find_remote(&deps.remote, ctx, &p.name)
        .await?
        .ok_or_else(|| not_found(&p.name))?;
    let url = first_remote_value(ctx, &p.name, UrlVariable::Url).await?;
    let push_url = first_remote_value(ctx, &p.name, UrlVariable::PushUrl).await?;
    let tagopt = ctx
        .engine
        .config
        .get(info, &format!("remote.{}.tagopt", p.name), &o)
        .await?;
    let prefix = format!("refs/remotes/{}/", p.name);
    let tracking = ctx
        .engine
        .refs
        .list(
            info,
            &RefListOptions {
                patterns: vec![prefix.clone()],
            },
            &o,
        )
        .await?;
    let head = format!("{prefix}HEAD");
    let refs: Vec<RemovedRef> = tracking
        .into_iter()
        .filter(|r| r.name.as_str().starts_with(&prefix) && r.name.as_str() != head)
        .map(|r| RemovedRef {
            ref_name: r.name.as_str().to_owned(),
            oid: r.oid.as_str().to_owned(),
        })
        .collect();
    let branches = ctx
        .engine
        .refs
        .list(
            info,
            &RefListOptions {
                patterns: vec!["refs/heads/".to_owned()],
            },
            &o,
        )
        .await?;
    let upstreams: Vec<RemovedUpstream> = branches
        .into_iter()
        .filter(|b| b.upstream_remote.as_deref() == Some(p.name.as_str()))
        .filter_map(|b| {
            b.upstream.map(|u| RemovedUpstream {
                branch: b.name.as_str().to_owned(),
                upstream: u.as_str().to_owned(),
            })
        })
        .collect();
    deps.remote.remove(info, &p.name, &o).await?;
    let credentials = found.credentials_in_url
        || url.as_deref().is_some_and(has_userinfo)
        || push_url.as_deref().is_some_and(has_userinfo);
    Ok(RemoteRemoveResult {
        remote: found,
        url: if credentials { None } else { url },
        push_url: if credentials { None } else { push_url },
        no_tags: tagopt.as_deref() == Some("--no-tags"),
        refs,
        upstreams,
    })
}

async fn restore_parts(
    deps: &RemoteHandlerDeps,
    ctx: &CommandContext,
    name: &str,
    result: &RemoteRemoveResult,
) -> Result<()> {
    let info = ctx.info();
    let o = CallOptions::default();
    // The configured value; the listed one is display text (redacted) and is only a fallback
    // for a push URL that is not in the repository's own configuration.
    let listed = result
        .remote
        .push_urls
        .first()
        .filter(|u| !u.contains(REDACTED));
    if let Some(push) = result.push_url.as_ref().or(listed) {
        deps.remote
            .set_url(info, name, push, &RemoteSetUrlOptions { push: true }, &o)
            .await?;
    }
    if let Some(refspec) = result.remote.fetch_refspecs.first()
        && *refspec != default_refspec(name)
    {
        ctx.engine
            .config
            .set(
                info,
                &format!("remote.{name}.fetch"),
                refspec,
                ConfigScope::Local,
                &o,
            )
            .await?;
    }
    for r in &result.refs {
        let target = ref_name(&r.ref_name)?;
        let value = oid(&r.oid)?;
        ctx.engine
            .ref_update
            .update(
                info,
                &UpdatableRef::Ref(target),
                &value,
                &ExpectedOld::MustNotExist,
                "undo: remote remove",
                &o,
            )
            .await?;
    }
    for u in &result.upstreams {
        let (Ok(branch), Ok(upstream)) = (RefName::parse(&u.branch), RefName::parse(&u.upstream))
        else {
            continue;
        };
        let present = ctx
            .engine
            .refs
            .list(
                info,
                &RefListOptions {
                    patterns: vec![u.branch.clone()],
                },
                &o,
            )
            .await?;
        // A branch deleted since then has no upstream to restore.
        if !present.iter().any(|r| r.name.as_str() == u.branch) {
            continue;
        }
        ctx.engine
            .branch
            .set_upstream(
                info,
                &UpstreamOptions {
                    branch,
                    upstream: Some(upstream),
                },
                &o,
            )
            .await?;
    }
    Ok(())
}

async fn restore_remote(
    deps: &RemoteHandlerDeps,
    ctx: &CommandContext,
    name: &str,
    result: &RemoteRemoveResult,
) -> Result<()> {
    let info = ctx.info();
    let Some(url) = &result.url else {
        return Err(remote_error(
            ErrorCode::PreconditionFailed,
            "remote.undo.urlWithCredentials",
            "The remote URL contained credentials, which are never recorded; add the remote \
             again by hand.",
        )
        .with_detail("name", name));
    };
    deps.remote
        .add(
            info,
            &RemoteAddOptions {
                name: name.to_owned(),
                url: url.clone(),
                no_tags: result.no_tags,
            },
            &CallOptions::default(),
        )
        .await?;
    let restored = restore_parts(deps, ctx, name, result).await;
    if restored.is_err()
        && let Err(back) = deps
            .remote
            .remove(info, name, &CallOptions::default())
            .await
    {
        tracing::error!(
            code = back.code().as_str(),
            "remote restore rollback failed"
        );
    }
    restored
}

/// `remote.remove` (also deletes the remote-tracking refs; undo restores them).
pub(crate) struct RemoteRemoveHandler {
    deps: RemoteHandlerDeps,
}

impl RemoteRemoveHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }
}

impl CommandHandler for RemoteRemoveHandler {
    type Params = RemoteRemoveParams;
    type Output = RemoteRemoveResult;

    remote_config_base!();

    fn command_type(&self) -> &'static str {
        "remote.remove"
    }

    fn validate(&self, p: &RemoteRemoveParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_name_issue("name", &p.name, &mut issues);
        issues
    }

    fn describe(&self, p: &RemoteRemoveParams) -> Message {
        Message::new("remote.cmd.remove", "Remove remote {name}")
            .with_param("name", p.name.as_str())
    }

    fn touches(&self, _p: &RemoteRemoveParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config, ChangeArea::Refs]
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRemoveParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            match find_remote(&self.deps.remote, ctx, &p.name).await? {
                None => Err(not_found(&p.name)),
                Some(_) => Ok(Vec::new()),
            }
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRemoveParams,
    ) -> BoxFuture<'a, Result<RemoteRemoveResult>> {
        Box::pin(remove_remote(&self.deps, ctx, p))
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRemoveParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a RemoteRemoveResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if let Some(found) = find_remote(&self.deps.remote, ctx, &p.name).await? {
                return if found.fetch_url == result.remote.fetch_url {
                    Ok(())
                } else {
                    Err(conflict(&p.name))
                };
            }
            restore_remote(&self.deps, ctx, &p.name, result).await
        })
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRemoveParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a RemoteRemoveResult,
    ) -> BoxFuture<'a, Result<RemoteRemoveResult>> {
        Box::pin(async move {
            let Some(found) = find_remote(&self.deps.remote, ctx, &p.name).await? else {
                return Ok(result.clone());
            };
            if found.fetch_url != result.remote.fetch_url {
                return Err(conflict(&p.name));
            }
            remove_remote(&self.deps, ctx, p).await
        })
    }
}

// --- remote.rename -------------------------------------------------------------------------------

/// What a rename attempt found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Moved {
    Done,
    Already,
    Conflict,
}

/// `remote.rename` (git moves the remote-tracking refs and upstream configuration).
pub(crate) struct RemoteRenameHandler {
    deps: RemoteHandlerDeps,
}

impl RemoteRenameHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }

    async fn move_remote(&self, ctx: &CommandContext, from: &str, to: &str) -> Result<Moved> {
        let listed = self
            .deps
            .remote
            .list(ctx.info(), &ctx.call_options())
            .await?;
        let has_from = listed.iter().any(|r| r.name == from);
        let has_to = listed.iter().any(|r| r.name == to);
        if !has_from && has_to {
            return Ok(Moved::Already);
        }
        if !has_from || has_to {
            return Ok(Moved::Conflict);
        }
        self.deps
            .remote
            .rename(ctx.info(), from, to, &ctx.call_options())
            .await?;
        Ok(Moved::Done)
    }
}

impl CommandHandler for RemoteRenameHandler {
    type Params = RemoteRenameParams;
    type Output = Remote;

    remote_config_base!();

    fn command_type(&self) -> &'static str {
        "remote.rename"
    }

    fn validate(&self, p: &RemoteRenameParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_name_issue("from", &p.from, &mut issues);
        remote_name_issue("to", &p.to, &mut issues);
        if p.from == p.to {
            issues.push(ParamIssue::new("", "the new name must differ"));
        }
        issues
    }

    fn describe(&self, p: &RemoteRenameParams) -> Message {
        Message::new("remote.cmd.rename", "Rename remote {from} to {to}")
            .with_param("from", p.from.as_str())
            .with_param("to", p.to.as_str())
    }

    fn touches(&self, _p: &RemoteRenameParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config, ChangeArea::Refs]
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRenameParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            let listed = self
                .deps
                .remote
                .list(ctx.info(), &ctx.call_options())
                .await?;
            if !listed.iter().any(|r| r.name == p.from) {
                return Err(not_found(&p.from));
            }
            if listed.iter().any(|r| r.name == p.to) {
                return Err(exists(&p.to));
            }
            Ok(Vec::new())
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRenameParams,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(async move {
            let renamed = self
                .deps
                .remote
                .rename(ctx.info(), &p.from, &p.to, &ctx.call_options())
                .await?;
            Ok(safe_remote(renamed))
        })
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRenameParams,
        _snapshot: &'a RepoSnapshot,
        _result: &'a Remote,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            match self.move_remote(ctx, &p.to, &p.from).await? {
                Moved::Conflict => Err(conflict(&p.to)),
                Moved::Done | Moved::Already => Ok(()),
            }
        })
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteRenameParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a Remote,
    ) -> BoxFuture<'a, Result<Remote>> {
        Box::pin(async move {
            if self.move_remote(ctx, &p.from, &p.to).await? == Moved::Conflict {
                return Err(conflict(&p.from));
            }
            let found = find_remote(&self.deps.remote, ctx, &p.to).await?;
            Ok(found.unwrap_or_else(|| result.clone()))
        })
    }
}

// --- remote.setUrl -------------------------------------------------------------------------------

/// `remote.setUrl` (fetch URL, or push URL with `push`).
pub(crate) struct RemoteSetUrlHandler {
    deps: RemoteHandlerDeps,
}

impl RemoteSetUrlHandler {
    pub(crate) fn new(deps: RemoteHandlerDeps) -> Self {
        Self { deps }
    }

    async fn set_to(
        &self,
        ctx: &CommandContext,
        p: &RemoteSetUrlParams,
        url: Option<&str>,
    ) -> Result<()> {
        let Some(url) = url else {
            return ctx
                .engine
                .config
                .unset(
                    ctx.info(),
                    &format!("remote.{}.{}", p.name, UrlVariable::of(p.push).as_str()),
                    ConfigScope::Local,
                    &CallOptions::default(),
                )
                .await;
        };
        self.deps
            .remote
            .set_url(
                ctx.info(),
                &p.name,
                url,
                &RemoteSetUrlOptions { push: p.push },
                &ctx.call_options(),
            )
            .await
            .map(drop)
    }
}

impl CommandHandler for RemoteSetUrlHandler {
    type Params = RemoteSetUrlParams;
    type Output = RemoteSetUrlResult;

    remote_config_base!();

    fn command_type(&self) -> &'static str {
        "remote.setUrl"
    }

    fn validate(&self, p: &RemoteSetUrlParams) -> Vec<ParamIssue> {
        let mut issues = Vec::new();
        remote_name_issue("name", &p.name, &mut issues);
        remote_url_issue(&p.url, &mut issues);
        issues
    }

    fn describe(&self, p: &RemoteSetUrlParams) -> Message {
        let message = if p.push {
            Message::new("remote.cmd.setPushUrl", "Change the push URL of {name}")
        } else {
            Message::new("remote.cmd.setUrl", "Change the URL of {name}")
        };
        message.with_param("name", p.name.as_str())
    }

    fn touches(&self, _p: &RemoteSetUrlParams) -> Vec<ChangeArea> {
        vec![ChangeArea::Config]
    }

    fn preconditions<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteSetUrlParams,
    ) -> BoxFuture<'a, Result<Vec<Warning>>> {
        Box::pin(async move {
            match find_remote(&self.deps.remote, ctx, &p.name).await? {
                None => Err(not_found(&p.name)),
                Some(_) => Ok(Vec::new()),
            }
        })
    }

    fn execute<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteSetUrlParams,
    ) -> BoxFuture<'a, Result<RemoteSetUrlResult>> {
        Box::pin(async move {
            let previous = first_remote_value(ctx, &p.name, UrlVariable::of(p.push)).await?;
            let set = self
                .deps
                .remote
                .set_url(
                    ctx.info(),
                    &p.name,
                    &p.url,
                    &RemoteSetUrlOptions { push: p.push },
                    &ctx.call_options(),
                )
                .await?;
            let previous = match previous {
                None => PreviousUrl::Unset,
                Some(u) if has_userinfo(&u) => PreviousUrl::Unrecorded,
                Some(u) => PreviousUrl::Url(u),
            };
            Ok(RemoteSetUrlResult {
                remote: safe_remote(set),
                previous,
            })
        })
    }

    fn undo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteSetUrlParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a RemoteSetUrlResult,
    ) -> BoxFuture<'a, Result<()>> {
        Box::pin(async move {
            if result.previous == PreviousUrl::Unrecorded {
                return Err(remote_error(
                    ErrorCode::PreconditionFailed,
                    "remote.undo.urlWithCredentials",
                    "The previous URL contained credentials, which are never recorded.",
                )
                .with_detail("name", p.name.as_str()));
            }
            let previous = result.previous.url();
            let current = first_remote_value(ctx, &p.name, UrlVariable::of(p.push)).await?;
            if current.as_deref() == previous {
                return Ok(());
            }
            if current.as_deref() != Some(p.url.as_str()) {
                return Err(undo_conflict("url", &[("name", p.name.as_str().into())]));
            }
            self.set_to(ctx, p, previous).await
        })
    }

    fn redo<'a>(
        &'a self,
        ctx: &'a CommandContext,
        p: &'a RemoteSetUrlParams,
        _snapshot: &'a RepoSnapshot,
        result: &'a RemoteSetUrlResult,
    ) -> BoxFuture<'a, Result<RemoteSetUrlResult>> {
        Box::pin(async move {
            let current = first_remote_value(ctx, &p.name, UrlVariable::of(p.push)).await?;
            if current.as_deref() != Some(p.url.as_str()) {
                if current.as_deref() != result.previous.url() {
                    return Err(undo_conflict("url", &[("name", p.name.as_str().into())]));
                }
                self.set_to(ctx, p, Some(&p.url)).await?;
            }
            let found = find_remote(&self.deps.remote, ctx, &p.name).await?;
            Ok(RemoteSetUrlResult {
                remote: found.unwrap_or_else(|| result.remote.clone()),
                previous: result.previous.clone(),
            })
        })
    }
}
