//! One marker type per method of the remote group (TS `RemoteMethods`): a call is typed by its
//! marker, `client.call::<FetchRun>(params, &opts)` (rust-coding-standards.md §14.2).
//! [`REMOTE_METHOD_NAMES`](crate::REMOTE_METHOD_NAMES) lists them in TS order.

use gitaverse_api::{NoParams, RepoIdParams};

use crate::params::{
    AutoFetchConfigureParams, AutoFetchPauseParams, AutoFetchResumeParams, CloneRunParams,
    CredentialForgetSessionParams, CredentialRespondParams, FetchRunParams, LfsTrackParams,
    LfsUntrackParams, ProxySetParams, ProxyWriteConfigParams, PullRunParams,
    PushCommitAndPushParams, PushDeleteRefsParams, PushPreviewParams, PushRunParams,
    PushTagsParams, RemoteAddParams, RemoteRefsParams, RemoteRemoveParams, RemoteRenameParams,
    RemoteSetUrlParams,
};
use crate::schemas::{
    AutoFetchPausesResult, AutoFetchStatusResult, CloneRunResult, CommandResultDto,
    CommitAndPushDto, CredentialPendingResult, CredentialRememberedResult, FetchValueDto,
    GitProxyConfigDto, LfsStatusDto, LfsTrackResult, LfsUntrackResult, ProxyGetResult,
    PullValueDto, PushPlanDto, PushRefsValueDto, PushValueDto, RemoteDto, RemoteListResult,
    RemoteRefsResult, RemoteRemoveResultDto, RemoteSetUrlResultDto,
};

gitaverse_api::api_method! {
    /// `remote.list`: the remotes in configuration order (URLs redacted).
    pub RemoteList = "remote.list" (RepoIdParams) -> RemoteListResult;
    /// `remote.add`: adds a remote (undoable).
    pub RemoteAdd = "remote.add" (RemoteAddParams) -> CommandResultDto<RemoteDto>;
    /// `remote.remove`: removes a remote with its remote-tracking refs (undoable).
    pub RemoteRemove = "remote.remove" (RemoteRemoveParams) -> CommandResultDto<RemoteRemoveResultDto>;
    /// `remote.rename`: renames a remote (undoable).
    pub RemoteRename = "remote.rename" (RemoteRenameParams) -> CommandResultDto<RemoteDto>;
    /// `remote.setUrl`: changes the fetch or push URL (undoable).
    pub RemoteSetUrl = "remote.setUrl" (RemoteSetUrlParams) -> CommandResultDto<RemoteSetUrlResultDto>;
    /// `remote.refs`: the refs a remote advertises (`ls-remote`).
    pub RemoteRefs = "remote.refs" (RemoteRefsParams) -> RemoteRefsResult;
    /// `fetch.run`: fetches, with `network.progress` events (undoable unless `record: false`).
    pub FetchRun = "fetch.run" (FetchRunParams) -> CommandResultDto<FetchValueDto>;
    /// `autoFetch.configure`: the auto-fetch interval of a repository (0 stops it).
    pub AutoFetchConfigure = "autoFetch.configure" (AutoFetchConfigureParams) -> ();
    /// `autoFetch.status`: the auto-fetch state of a repository.
    pub AutoFetchStatus = "autoFetch.status" (RepoIdParams) -> AutoFetchStatusResult;
    /// `autoFetch.pause`: pauses every auto-fetch for a reason.
    pub AutoFetchPause = "autoFetch.pause" (AutoFetchPauseParams) -> AutoFetchPausesResult;
    /// `autoFetch.resume`: ends a pause (every pause without a reason).
    pub AutoFetchResume = "autoFetch.resume" (AutoFetchResumeParams) -> AutoFetchPausesResult;
    /// `pull.run`: fetches the upstream and integrates it (undoable).
    pub PullRun = "pull.run" (PullRunParams) -> CommandResultDto<PullValueDto>;
    /// `push.run`: pushes one branch.
    pub PushRun = "push.run" (PushRunParams) -> CommandResultDto<PushValueDto>;
    /// `push.preview`: what `push.run` would do, without pushing.
    pub PushPreview = "push.preview" (PushPreviewParams) -> PushPlanDto;
    /// `push.tags`: pushes tags.
    pub PushTags = "push.tags" (PushTagsParams) -> CommandResultDto<PushRefsValueDto>;
    /// `push.deleteRefs`: deletes branches and tags on a remote.
    pub PushDeleteRefs = "push.deleteRefs" (PushDeleteRefsParams) -> CommandResultDto<PushRefsValueDto>;
    /// `push.commitAndPush`: commits, then pushes (a failed push keeps the commit).
    pub PushCommitAndPush = "push.commitAndPush" (PushCommitAndPushParams) -> CommitAndPushDto;
    /// `clone.run`: clones into an absolute destination, with `network.progress` events.
    pub CloneRun = "clone.run" (CloneRunParams) -> CloneRunResult;
    /// `credential.respond`: answers (or declines) a pending credential prompt.
    pub CredentialRespond = "credential.respond" (CredentialRespondParams) -> ();
    /// `credential.pending`: the prompts waiting for an answer.
    pub CredentialPending = "credential.pending" (NoParams) -> CredentialPendingResult;
    /// `credential.remembered`: hosts and keys with remembered answers.
    pub CredentialRemembered = "credential.remembered" (NoParams) -> CredentialRememberedResult;
    /// `credential.forgetSession`: forgets remembered answers of a host (or all).
    pub CredentialForgetSession = "credential.forgetSession" (CredentialForgetSessionParams) -> ();
    /// `credential.forgetAll`: forgets everything, the credential helpers' entries included.
    pub CredentialForgetAll = "credential.forgetAll" (NoParams) -> ();
    /// `proxy.get`: the per-command proxy settings.
    pub ProxyGet = "proxy.get" (NoParams) -> ProxyGetResult;
    /// `proxy.set`: sets (or with `null` clears) the per-command proxy settings.
    pub ProxySet = "proxy.set" (ProxySetParams) -> ();
    /// `proxy.readConfig`: `http.proxy` and `http.sslCAInfo` of a repository.
    pub ProxyReadConfig = "proxy.readConfig" (RepoIdParams) -> GitProxyConfigDto;
    /// `proxy.writeConfig`: writes them (global or local).
    pub ProxyWriteConfig = "proxy.writeConfig" (ProxyWriteConfigParams) -> ();
    /// `lfs.status`: whether LFS is installed and used.
    pub LfsStatus = "lfs.status" (RepoIdParams) -> LfsStatusDto;
    /// `lfs.track`: routes patterns through LFS in `.gitattributes`.
    pub LfsTrack = "lfs.track" (LfsTrackParams) -> LfsTrackResult;
    /// `lfs.untrack`: removes the LFS lines of patterns.
    pub LfsUntrack = "lfs.untrack" (LfsUntrackParams) -> LfsUntrackResult;
}
