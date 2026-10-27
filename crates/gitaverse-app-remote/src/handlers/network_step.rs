//! Network calls made from inside a command handler: serialised per repository through the
//! gate, with the handler's kill-class token, askpass and progress forwarded as `op.progress`
//! and `op.output` events (port of `remote/handlers/network-step.ts`).

use std::sync::Arc;

use gitaverse_app_commands::{CommandContext, OutputChunk, OutputStream, Progress};
use gitaverse_kernel::{CallOptions, Result};
use gitaverse_ports::{NetworkOperation, NetworkOptions, ProgressEvent, RefChange};

use super::RemoteHandlerDeps;
use crate::network::{NetworkCall, ProgressListener, run_network};
use crate::support::INTERNAL_REF_PREFIX;

/// Forwards git progress to the command's events.
pub(crate) fn progress_forwarder(ctx: &CommandContext) -> ProgressListener {
    let ctx = ctx.clone();
    Arc::new(move |e: &ProgressEvent| match e {
        ProgressEvent::Progress(p) => ctx.progress(&Progress {
            phase: p.title.clone().into(),
            done: Some(p.current),
            total: p.total,
            message: None,
        }),
        ProgressEvent::Message(m) => ctx.output(&OutputChunk {
            stream: OutputStream::Stderr,
            text: m.text.clone(),
        }),
    })
}

/// Runs one network command of `operation` for the handler's repository.
pub(crate) async fn network_step<R, F>(
    deps: &RemoteHandlerDeps,
    ctx: &CommandContext,
    operation: &str,
    start: F,
) -> Result<R>
where
    F: FnOnce(&NetworkOptions, &CallOptions) -> NetworkOperation<R>,
{
    let repo_id = ctx.session.id.as_str().to_owned();
    let call = NetworkCall {
        operation: operation.to_owned(),
        repo_id: Some(repo_id.clone()),
        opts: ctx.call_options(),
        on_progress: Some(progress_forwarder(ctx)),
    };
    let network = &deps.network;
    network
        .gate
        .run(
            &repo_id,
            || run_network(network, &call, start),
            &ctx.call_options(),
        )
        .await
}

/// Drops changes of our own refs (a fetch never touches them; a concurrent command might).
pub(crate) fn public_changes(updates: Vec<RefChange>) -> Vec<RefChange> {
    updates
        .into_iter()
        .filter(|u| !u.ref_name.starts_with(INTERNAL_REF_PREFIX))
        .collect()
}
