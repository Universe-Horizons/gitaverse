//! Remote configuration (port of `remote/remotes.ts`): `git remote add/remove/rename/set-url`
//! and the configured list.

use std::sync::LazyLock;

use gitaverse_domain::RepositoryInfo;
use gitaverse_git_write::internal::{Refinement, engine_error, text};
use gitaverse_kernel::{CallOptions, ErrorCode, MessageParam, Result};
use gitaverse_ports::{Remote, RemoteAddOptions, RemoteSetUrlOptions};

use crate::context::RemoteContext;
use crate::validate::{check_remote_name, check_url, display_url};

/// Messages the shared classifier leaves generic for `git remote`.
pub(crate) static REMOTE_RULES: LazyLock<Vec<Refinement>> = LazyLock::new(|| {
    vec![
        Refinement::new(
            "error.git.remoteMissing",
            r"^error: No such remote:|^fatal: No such remote",
            true,
            ErrorCode::NotFound,
            "The remote does not exist.",
        ),
        Refinement::new(
            "error.git.remoteExists",
            r"^error: remote \S+ already exists\.|^fatal: remote \S+ already exists\.",
            true,
            ErrorCode::PreconditionFailed,
            "A remote with this name already exists.",
        )
        .reason("alreadyExists"),
    ]
});

#[derive(Default)]
struct Accumulated {
    url: Option<String>,
    push_urls: Vec<String>,
    fetch: Vec<String>,
}

/// Parses `git config -z --get-regexp ^remote\.` output (`key\nvalue\0` records) into remotes
/// in first-appearance order. Keys are `remote.<name>.<var>`; `<name>` may contain dots.
pub(crate) fn parse_remote_config(bytes: &[u8]) -> Vec<Remote> {
    let mut by_name: Vec<(String, Accumulated)> = Vec::new();
    for record in text(bytes).split('\0') {
        if record.is_empty() {
            continue;
        }
        let (key, value) = record.split_once('\n').unwrap_or((record, ""));
        let Some(rest) = key.strip_prefix("remote.") else {
            continue;
        };
        let Some(dot) = rest.rfind('.') else {
            continue;
        };
        if dot == 0 {
            continue;
        }
        let name = rest.get(..dot).unwrap_or("");
        let variable = rest.get(dot + 1..).unwrap_or("").to_lowercase();
        let at = if let Some(at) = by_name.iter().position(|(n, _)| n == name) {
            at
        } else {
            by_name.push((name.to_owned(), Accumulated::default()));
            by_name.len() - 1
        };
        let Some((_, acc)) = by_name.get_mut(at) else {
            continue;
        };
        match variable.as_str() {
            "url" => {
                if acc.url.is_none() {
                    acc.url = Some(value.to_owned());
                }
            }
            "pushurl" => acc.push_urls.push(value.to_owned()),
            "fetch" => acc.fetch.push(value.to_owned()),
            _ => {}
        }
    }
    by_name
        .into_iter()
        // A section with only unrelated keys (e.g. `remote.x.prune`) is not a remote.
        .filter(|(_, acc)| acc.url.is_some() || !acc.push_urls.is_empty())
        .map(|(name, acc)| {
            let fetch_url = acc.url.as_deref().map(display_url);
            let push_urls: Vec<_> = acc.push_urls.iter().map(|u| display_url(u)).collect();
            let credentials_in_url = fetch_url.as_ref().is_some_and(|f| f.credentials)
                || push_urls.iter().any(|p| p.credentials);
            Remote {
                name,
                fetch_url: fetch_url.map(|f| f.url),
                push_urls: push_urls.into_iter().map(|p| p.url).collect(),
                fetch_refspecs: acc.fetch,
                credentials_in_url,
            }
        })
        .collect()
}

fn find_remote(all: Vec<Remote>, name: &str) -> Result<Remote> {
    all.into_iter().find(|r| r.name == name).ok_or_else(|| {
        engine_error(
            ErrorCode::NotFound,
            "error.remote.remoteMissing",
            "The remote {name} does not exist.",
            Vec::new(),
            &[("name", MessageParam::from(name))],
        )
    })
}

/// Remotes in configuration order.
pub(crate) async fn list(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    opts: &CallOptions,
) -> Result<Vec<Remote>> {
    let out = ctx
        .run(
            &ctx.git(Some(repo))
                .sub("config")
                .flag("-z")
                .flag("--get-regexp")
                .arg("^remote\\.")
                .read_only()
                .expect_exit(&[0, 1]),
            opts,
            &[],
        )
        .await?;
    Ok(if out.exit_code == 1 {
        Vec::new()
    } else {
        parse_remote_config(&out.stdout)
    })
}

async fn find(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    name: &str,
    opts: &CallOptions,
) -> Result<Remote> {
    find_remote(list(ctx, repo, opts).await?, name)
}

/// `git remote add [--no-tags]`, then the new remote read back.
pub(crate) async fn add(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    add: &RemoteAddOptions,
    opts: &CallOptions,
) -> Result<Remote> {
    let name = check_remote_name(&add.name)?;
    let url = check_url(&add.url)?;
    let mut b = ctx.git(Some(repo)).sub("remote add");
    if add.no_tags {
        b = b.flag("--no-tags");
    }
    ctx.exec(&b.arg(name).arg(url), opts, &REMOTE_RULES).await?;
    find(ctx, repo, name, opts).await
}

/// `git remote remove`.
pub(crate) async fn remove(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    name: &str,
    opts: &CallOptions,
) -> Result<()> {
    let n = check_remote_name(name)?;
    ctx.exec(
        &ctx.git(Some(repo)).sub("remote remove").arg(n),
        opts,
        &REMOTE_RULES,
    )
    .await
}

/// `git remote rename --no-progress`, then the renamed remote read back.
pub(crate) async fn rename(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    from: &str,
    to: &str,
    opts: &CallOptions,
) -> Result<Remote> {
    let a = check_remote_name(from)?;
    let b = check_remote_name(to)?;
    ctx.exec(
        &ctx.git(Some(repo))
            .sub("remote rename")
            .flag("--no-progress")
            .arg(a)
            .arg(b),
        opts,
        &REMOTE_RULES,
    )
    .await?;
    find(ctx, repo, b, opts).await
}

/// `git remote set-url [--push]`, then the remote read back.
pub(crate) async fn set_url(
    ctx: &RemoteContext,
    repo: &RepositoryInfo,
    name: &str,
    url: &str,
    set: &RemoteSetUrlOptions,
    opts: &CallOptions,
) -> Result<Remote> {
    let n = check_remote_name(name)?;
    let u = check_url(url)?;
    let mut b = ctx.git(Some(repo)).sub("remote set-url");
    if set.push {
        b = b.flag("--push");
    }
    ctx.exec(&b.arg(n).arg(u), opts, &REMOTE_RULES).await?;
    find(ctx, repo, n, opts).await
}
