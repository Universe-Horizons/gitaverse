//! One marker type per method of the local group (TS `LocalMethods`): the call is typed by its
//! marker, `client.call::<StagingStage>(params, &opts)` (rust-coding-standards.md §14.2).
//! [`LOCAL_METHOD_NAMES`](crate::LOCAL_METHOD_NAMES) lists them in TS order.

use gitaverse_api::{NoParams, RepoIdParams};

use crate::schemas::{
    BranchCheckoutParams, BranchCreateParams, BranchDeleteParams, BranchRenameParams,
    BranchSetUpstreamParams, CommandResultDto, CommandsCancelParams, CommandsListResult,
    CommandsRunParams, CommitAmendMessageParams, CommitCreateParams, CommitPreviewTrailersParams,
    CommitPreviewTrailersResult, CommitTemplateResult, GpgKeyDto, HistoryResetParams,
    HistoryRevertParams, HooksSetEnabledParams, HooksSetPathParams, HooksViewDto, IgnoreAddParams,
    IgnoreStopTrackingParams, InitCreateParams, InitCreateResult, InitTemplatesResult,
    SignatureStatusDto, SigningConfigureParams, SigningGenerateGpgKeyParams,
    SigningInspectSshKeyFilesParams, SigningListGpgKeysResult, SigningListSshKeysResult,
    SigningSignersAddParams, SigningSignersListResult, SigningSignersRemoveParams,
    SigningStatusDto, SigningVerifyParams, SshKeyFilesDto, StagingApplyPatchParams,
    StagingCleanParams, StagingDiscardParams, StagingRestoreParams, StagingRevertHunkParams,
    StagingStageHunksParams, StagingStageParams, StagingUnstageHunksParams, StagingUnstageParams,
    StashApplyParams, StashApplyPathsParams, StashDropParams, StashListResult, StashPopParams,
    StashPushParams, StashRenameParams, SubmoduleAddParams, SubmoduleInitParams,
    SubmoduleListResult, SubmoduleRemoveParams, SubmoduleUpdateParams, TagCreateParams,
    TagDeleteParams, TagMoveParams, TagRenameParams, UndoEntriesResult, UndoPruneParams,
    WorktreeAddParams, WorktreeChangesResult, WorktreeListResult, WorktreeLockParams,
    WorktreeLossDto, WorktreePruneParams, WorktreeRemoveParams, WorktreeUnlockParams,
};

gitaverse_api::api_method! {
    /// `commands.run`: runs any command kind; the operation id is the correlation id.
    pub CommandsRun = "commands.run" (CommandsRunParams) -> CommandResultDto;
    /// `commands.list`: the registered command handlers.
    pub CommandsList = "commands.list" (NoParams) -> CommandsListResult;
    /// `commands.cancel`: cancels a queued or running operation (unknown ids are ignored).
    pub CommandsCancel = "commands.cancel" (CommandsCancelParams) -> ();

    /// `undo.entries`: the undo journal, redacted.
    pub UndoEntries = "undo.entries" (RepoIdParams) -> UndoEntriesResult;
    /// `undo.undo`: undoes the newest entry; the value is the entry.
    pub UndoUndo = "undo.undo" (RepoIdParams) -> CommandResultDto;
    /// `undo.redo`: redoes the oldest undone entry; the value is the entry.
    pub UndoRedo = "undo.redo" (RepoIdParams) -> CommandResultDto;
    /// `undo.prune`: keeps the newest entries.
    pub UndoPrune = "undo.prune" (UndoPruneParams) -> ();

    /// `staging.stage`: stages paths.
    pub StagingStage = "staging.stage" (StagingStageParams) -> CommandResultDto;
    /// `staging.unstage`: unstages paths.
    pub StagingUnstage = "staging.unstage" (StagingUnstageParams) -> CommandResultDto;
    /// `staging.stageHunks`: stages hunks or lines of one file.
    pub StagingStageHunks = "staging.stageHunks" (StagingStageHunksParams) -> CommandResultDto;
    /// `staging.unstageHunks`: unstages hunks or lines of one file.
    pub StagingUnstageHunks = "staging.unstageHunks" (StagingUnstageHunksParams) -> CommandResultDto;
    /// `staging.applyPatch`: applies a patch to the index and/or the worktree.
    pub StagingApplyPatch = "staging.applyPatch" (StagingApplyPatchParams) -> CommandResultDto;
    /// `staging.discard`: discards changes of paths or hunks (backed up for undo).
    pub StagingDiscard = "staging.discard" (StagingDiscardParams) -> CommandResultDto;
    /// `staging.clean`: deletes untracked files (backed up for undo).
    pub StagingClean = "staging.clean" (StagingCleanParams) -> CommandResultDto;
    /// `staging.revertHunk`: reverts hunks of a commit's diff.
    pub StagingRevertHunk = "staging.revertHunk" (StagingRevertHunkParams) -> CommandResultDto;
    /// `staging.restore`: restores paths from a commit.
    pub StagingRestore = "staging.restore" (StagingRestoreParams) -> CommandResultDto;

    /// `commit.create`: commits (or amends).
    pub CommitCreate = "commit.create" (CommitCreateParams) -> CommandResultDto;
    /// `commit.amendMessage`: rewords HEAD.
    pub CommitAmendMessage = "commit.amendMessage" (CommitAmendMessageParams) -> CommandResultDto;
    /// `commit.template`: the commit template without comment lines.
    pub CommitTemplate = "commit.template" (RepoIdParams) -> CommitTemplateResult;
    /// `commit.previewTrailers`: the message with deduplicated `Co-authored-by` trailers.
    pub CommitPreviewTrailers = "commit.previewTrailers" (CommitPreviewTrailersParams) -> CommitPreviewTrailersResult;

    /// `branch.create`: creates a branch.
    pub BranchCreate = "branch.create" (BranchCreateParams) -> CommandResultDto;
    /// `branch.delete`: deletes branches.
    pub BranchDelete = "branch.delete" (BranchDeleteParams) -> CommandResultDto;
    /// `branch.rename`: renames a branch.
    pub BranchRename = "branch.rename" (BranchRenameParams) -> CommandResultDto;
    /// `branch.checkout`: checks out a branch or revision.
    pub BranchCheckout = "branch.checkout" (BranchCheckoutParams) -> CommandResultDto;
    /// `branch.setUpstream`: sets or unsets the upstream of a branch.
    pub BranchSetUpstream = "branch.setUpstream" (BranchSetUpstreamParams) -> CommandResultDto;

    /// `tag.create`: creates a lightweight or annotated tag.
    pub TagCreate = "tag.create" (TagCreateParams) -> CommandResultDto;
    /// `tag.delete`: deletes tags.
    pub TagDelete = "tag.delete" (TagDeleteParams) -> CommandResultDto;
    /// `tag.rename`: renames a tag.
    pub TagRename = "tag.rename" (TagRenameParams) -> CommandResultDto;
    /// `tag.move`: moves a tag.
    pub TagMove = "tag.move" (TagMoveParams) -> CommandResultDto;

    /// `stash.list`: the stash entries, newest first.
    pub StashList = "stash.list" (RepoIdParams) -> StashListResult;
    /// `stash.push`: stashes local changes.
    pub StashPush = "stash.push" (StashPushParams) -> CommandResultDto;
    /// `stash.apply`: applies an entry.
    pub StashApply = "stash.apply" (StashApplyParams) -> CommandResultDto;
    /// `stash.pop`: applies and drops an entry.
    pub StashPop = "stash.pop" (StashPopParams) -> CommandResultDto;
    /// `stash.drop`: drops entries.
    pub StashDrop = "stash.drop" (StashDropParams) -> CommandResultDto;
    /// `stash.applyPaths`: restores single files from an entry.
    pub StashApplyPaths = "stash.applyPaths" (StashApplyPathsParams) -> CommandResultDto;
    /// `stash.rename`: renames an entry.
    pub StashRename = "stash.rename" (StashRenameParams) -> CommandResultDto;

    /// `history.reset`: resets HEAD.
    pub HistoryReset = "history.reset" (HistoryResetParams) -> CommandResultDto;
    /// `history.revert`: reverts commits.
    pub HistoryRevert = "history.revert" (HistoryRevertParams) -> CommandResultDto;

    /// `worktree.list`: the worktrees.
    pub WorktreeList = "worktree.list" (RepoIdParams) -> WorktreeListResult;
    /// `worktree.changes`: the number of changed files of one worktree.
    pub WorktreeChanges = "worktree.changes" (WorktreeUnlockParams) -> WorktreeChangesResult;
    /// `worktree.loss`: what removing a worktree would delete.
    pub WorktreeLoss = "worktree.loss" (WorktreeUnlockParams) -> WorktreeLossDto;
    /// `worktree.add`: adds a linked worktree.
    pub WorktreeAdd = "worktree.add" (WorktreeAddParams) -> CommandResultDto;
    /// `worktree.remove`: removes a linked worktree.
    pub WorktreeRemove = "worktree.remove" (WorktreeRemoveParams) -> CommandResultDto;
    /// `worktree.lock`: locks a worktree.
    pub WorktreeLock = "worktree.lock" (WorktreeLockParams) -> CommandResultDto;
    /// `worktree.unlock`: unlocks a worktree.
    pub WorktreeUnlock = "worktree.unlock" (WorktreeUnlockParams) -> CommandResultDto;
    /// `worktree.prune`: prunes stale worktree records.
    pub WorktreePrune = "worktree.prune" (WorktreePruneParams) -> CommandResultDto;

    /// `submodule.list`: the submodules (URLs redacted).
    pub SubmoduleList = "submodule.list" (RepoIdParams) -> SubmoduleListResult;
    /// `submodule.add`: adds a submodule.
    pub SubmoduleAdd = "submodule.add" (SubmoduleAddParams) -> CommandResultDto;
    /// `submodule.init`: initialises submodules.
    pub SubmoduleInit = "submodule.init" (SubmoduleInitParams) -> CommandResultDto;
    /// `submodule.update`: updates submodules.
    pub SubmoduleUpdate = "submodule.update" (SubmoduleUpdateParams) -> CommandResultDto;
    /// `submodule.remove`: removes a submodule.
    pub SubmoduleRemove = "submodule.remove" (SubmoduleRemoveParams) -> CommandResultDto;

    /// `ignore.add`: adds an ignore pattern.
    pub IgnoreAdd = "ignore.add" (IgnoreAddParams) -> CommandResultDto;
    /// `ignore.stopTracking`: untracks paths (keeps the files).
    pub IgnoreStopTracking = "ignore.stopTracking" (IgnoreStopTrackingParams) -> CommandResultDto;

    /// `init.create`: creates a repository with templates.
    pub InitCreate = "init.create" (InitCreateParams) -> InitCreateResult;
    /// `init.templates`: the template catalogue.
    pub InitTemplates = "init.templates" (NoParams) -> InitTemplatesResult;

    /// `hooks.list`: the hooks.
    pub HooksList = "hooks.list" (RepoIdParams) -> HooksViewDto;
    /// `hooks.setPath`: sets or unsets `core.hooksPath` (the `hooks.setHooksPath` command).
    pub HooksSetPath = "hooks.setPath" (HooksSetPathParams) -> CommandResultDto;
    /// `hooks.setEnabled`: enables or disables a hook.
    pub HooksSetEnabled = "hooks.setEnabled" (HooksSetEnabledParams) -> CommandResultDto;

    /// `signing.status`: the signing configuration and its problems.
    pub SigningStatus = "signing.status" (RepoIdParams) -> SigningStatusDto;
    /// `signing.listGpgKeys`: the secret GPG keys.
    pub SigningListGpgKeys = "signing.listGpgKeys" (NoParams) -> SigningListGpgKeysResult;
    /// `signing.generateGpgKey`: generates a GPG key.
    pub SigningGenerateGpgKey = "signing.generateGpgKey" (SigningGenerateGpgKeyParams) -> GpgKeyDto;
    /// `signing.listSshKeys`: the SSH public keys of the home directory.
    pub SigningListSshKeys = "signing.listSshKeys" (NoParams) -> SigningListSshKeysResult;
    /// `signing.inspectSshKeyFiles`: what the two halves of an SSH key pair are (Rust addition).
    pub SigningInspectSshKeyFiles = "signing.inspectSshKeyFiles" (SigningInspectSshKeyFilesParams) -> SshKeyFilesDto;
    /// `signing.configure`: writes a signing preset (journaled).
    pub SigningConfigure = "signing.configure" (SigningConfigureParams) -> CommandResultDto;
    /// `signing.signers.list`: the allowed signers file.
    pub SigningSignersList = "signing.signers.list" (RepoIdParams) -> SigningSignersListResult;
    /// `signing.signers.add`: adds an allowed signer.
    pub SigningSignersAdd = "signing.signers.add" (SigningSignersAddParams) -> ();
    /// `signing.signers.remove`: removes an allowed signer.
    pub SigningSignersRemove = "signing.signers.remove" (SigningSignersRemoveParams) -> ();
    /// `signing.verify`: verifies a commit signature.
    pub SigningVerify = "signing.verify" (SigningVerifyParams) -> SignatureStatusDto;
}
