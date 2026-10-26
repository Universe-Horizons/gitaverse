//! `git ls-remote --symref`: the refs a remote advertises (port of `remote/ls-remote.ts`).

use std::collections::BTreeMap;

use gitaverse_domain::{Oid, RepositoryInfo};
use gitaverse_git_write::internal::text;
use gitaverse_kernel::{AppError, CallOptions, ErrorCode, Message, MessageParam, Result};
use gitaverse_ports::{LsRemoteOptions, LsRemoteResult, NetworkOptions, RemoteRef};

use crate::context::RemoteContext;
use crate::network::{NetworkSpec, run_network};
use crate::validate::{check_remote_or_url, check_remote_ref, invalid};

fn parse_error(line: &str) -> AppError {
    let near: String = line.chars().take(200).collect();
    AppError::new(
        ErrorCode::ParseError,
        Message::new("error.remote.lsRemoteLine", "Unexpected ls-remote output."),
    )
    .with_detail("line", near)
}

/// Parses `ls-remote --symref` output: `<oid>\t<ref>`, `<oid>\t<tag>^{}` (peeled value of the
/// preceding annotated tag) and `ref: <target>\t<name>` (symbolic refs, before their value).
///
/// # Errors
///
/// `ParseError` on a malformed line.
pub fn parse_ls_remote(bytes: &[u8]) -> Result<LsRemoteResult> {
    let mut refs: Vec<RemoteRef> = Vec::new();
    let mut index: BTreeMap<String, usize> = BTreeMap::new();
    let mut symrefs: BTreeMap<String, String> = BTreeMap::new();
    for raw in text(bytes).split('\n') {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        if line.is_empty() {
            continue;
        }
        let Some((left, name)) = line.split_once('\t') else {
            return Err(parse_error(line));
        };
        if left.is_empty() || name.is_empty() {
            return Err(parse_error(line));
        }
        if let Some(target) = left.strip_prefix("ref: ") {
            symrefs.insert(name.to_owned(), target.to_owned());
            continue;
        }
        let oid = Oid::parse(left).map_err(|_| parse_error(line))?;
        if let Some(base) = name.strip_suffix("^{}") {
            let prev = index
                .get(base)
                .and_then(|at| refs.get_mut(*at))
                .ok_or_else(|| parse_error(line))?;
            prev.peeled = Some(oid);
            continue;
        }
        index.insert(name.to_owned(), refs.len());
        refs.push(RemoteRef {
            name: name.to_owned(),
            oid,
            peeled: None,
            symref: symrefs.get(name).cloned(),
        });
    }
    Ok(LsRemoteResult {
        refs,
        head: symrefs.get("HEAD").cloned(),
    })
}

/// `git ls-remote` (network; no progress).
pub(crate) async fn ls_remote(
    ctx: &RemoteContext,
    repo: Option<&RepositoryInfo>,
    remote_or_url: &str,
    ls: &LsRemoteOptions,
    network: &NetworkOptions,
    opts: &CallOptions,
) -> Result<LsRemoteResult> {
    let target = check_remote_or_url(remote_or_url)?;
    if repo.is_none() && !target.contains([':', '/', '\\']) {
        return Err(invalid(
            "error.remote.remoteNeedsRepo",
            "A remote name needs a repository; pass a URL instead.",
            &[] as &[(&str, MessageParam)],
            Vec::new(),
        ));
    }
    let mut b = ctx.git(repo).sub("ls-remote").flag("--symref");
    if ls.heads {
        b = b.flag("--heads");
    }
    if ls.tags {
        b = b.flag("--tags");
    }
    b = b.arg(target);
    for p in &ls.patterns {
        b = b.arg(check_remote_ref(p, true)?);
    }
    let out = run_network(
        ctx,
        NetworkSpec {
            builder: b,
            network,
            opts,
            control: None,
            lock_scope: None,
        },
    )
    .await?;
    parse_ls_remote(&out.stdout)
}
