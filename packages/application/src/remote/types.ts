/**
 * Records of the remote services: command kinds with their parameter and result maps, service
 * requests and outcomes. Everything is plain, immutable, JSON-serialisable data (the journal
 * stores parameters and results).
 */
import type { Oid } from '@git-averse/domain';

import type { PushRefUpdate, RefChange, Remote } from './ports.js';

/** The command kinds of this module (outside the pipeline's closed `commandKinds`, see index.ts). */
export const remoteCommandKinds = [
  'remote.add',
  'remote.remove',
  'remote.rename',
  'remote.setUrl',
  'fetch',
  'pull',
  'push',
  'push.tags',
  'push.delete',
] as const;

/** A remote command kind. */
export type RemoteCommandKind = (typeof remoteCommandKinds)[number];

/** `remote.add`. */
export interface RemoteAddParams {
  readonly name: string;
  readonly url: string;
  readonly noTags: boolean;
}

/** `remote.remove`. */
export interface RemoteRemoveParams {
  readonly name: string;
}

/** A remote-tracking ref removed with its remote (restored by undo). */
export interface RemovedRef {
  readonly ref: string;
  readonly oid: string;
}

/** A branch whose upstream pointed at the removed remote (restored by undo). */
export interface RemovedUpstream {
  readonly branch: string;
  readonly upstream: string;
}

/** Result of `remote.remove`: what undo needs to put the remote back. */
export interface RemoteRemoveResult {
  readonly remote: Remote;
  /** The fetch URL as configured, `null` when it embedded credentials (then undo refuses). */
  readonly url: string | null;
  /**
   * The first push URL as configured (`remote.pushUrls` is redacted for display and must not be
   * written back); absent when there is none in the repository's configuration.
   */
  readonly pushUrl?: string;
  readonly noTags: boolean;
  readonly refs: readonly RemovedRef[];
  readonly upstreams: readonly RemovedUpstream[];
}

/** `remote.rename`. */
export interface RemoteRenameParams {
  readonly from: string;
  readonly to: string;
}

/** `remote.setUrl`. */
export interface RemoteSetUrlParams {
  readonly name: string;
  readonly url: string;
  /** Change the push URL instead of the fetch URL. */
  readonly push: boolean;
}

/** Result of `remote.setUrl`. */
export interface RemoteSetUrlResult {
  readonly remote: Remote;
  /**
   * The replaced URL (`null`: none was set, undo unsets the key). `undefined` when it embedded
   * credentials (never journaled), then undo refuses.
   */
  readonly previous?: string | null;
}

/** `fetch`: records the ref changes of a fetch that already ran (see `FetchService`). */
export interface FetchRecordParams {
  readonly remotes: readonly string[] | 'all';
  readonly updates: readonly RefChange[];
}

/** Result of `fetch`: the changes that still held when they were recorded. */
export interface FetchRecordResult {
  readonly updates: readonly RefChange[];
}

/** Pull modes (F-075); `auto` follows `branch.<name>.rebase`, `pull.rebase` and `pull.ff`. */
export const pullModes = ['auto', 'ff-only', 'merge', 'rebase'] as const;

/** A pull mode. */
export type PullMode = (typeof pullModes)[number];

/** `pull`. Resolved by `PullService` (journaled as such). */
export interface PullParams {
  readonly mode: PullMode;
  /** Rebase with `--autostash` (default true). */
  readonly autostash: boolean;
  /** The checked-out branch (`refs/heads/...`). */
  readonly branch: string;
  /** Its upstream remote (`.` for a local upstream: nothing is fetched). */
  readonly remote: string;
  /** The upstream as a local ref (`refs/remotes/<remote>/<b>`, or `refs/heads/<b>` for `.`). */
  readonly upstream: string;
}

/** How a pull integrated the upstream. */
export type PullStatus = 'upToDate' | 'fastForward' | 'merged' | 'rebased' | 'conflicts';

/** Result of `pull`. */
export interface PullResult {
  readonly branch: string;
  readonly upstream: string;
  /** The strategy chosen (after `auto` resolution). */
  readonly strategy: PullStrategyKind;
  readonly status: PullStatus;
  readonly before: Oid;
  /** HEAD afterwards (`before` for `upToDate` and stopped merges). */
  readonly after: Oid;
  /** Remote-tracking refs the pull's fetch changed. */
  readonly fetched: readonly RefChange[];
  /** Number of conflicted paths when `status` is `conflicts`. */
  readonly conflicts: number;
  /** With autostash: whether the stashed changes came back cleanly. */
  readonly autostash?: 'applied' | 'conflicted';
}

/** The resolved pull strategy. */
export type PullStrategyKind = 'ffOnly' | 'merge' | 'rebase';

/** `push` of one branch. */
export interface PushParams {
  readonly remote: string;
  /** Local branch (`refs/heads/...`). */
  readonly branch: string;
  /** Remote branch (`refs/heads/...` on the remote). */
  readonly remoteBranch: string;
  /** `lease`: `--force-with-lease` expecting `expect`. */
  readonly force: 'lease' | false;
  /** Expected remote value for the lease (`null`: must not exist). */
  readonly expect?: string | null | undefined;
  readonly setUpstream: boolean;
  readonly followTags: boolean;
  readonly noVerify: boolean;
}

/** Result of `push`. */
export interface PushOutcome {
  readonly remote: string;
  readonly branch: string;
  readonly remoteBranch: string;
  readonly updates: readonly PushRefUpdate[];
  readonly forced: boolean;
  readonly upstreamSet: boolean;
}

/** `push.tags`. */
export interface PushTagsParams {
  readonly remote: string;
  /** Full tag refs, or every tag. */
  readonly tags: readonly string[] | 'all';
}

/** `push.delete`: deletes refs on the remote (F-078). */
export interface PushDeleteParams {
  readonly remote: string;
  /** Full remote ref names (`refs/heads/x`, `refs/tags/v1`). */
  readonly refs: readonly string[];
}

/** Result of `push.tags` and `push.delete`. */
export interface PushRefsOutcome {
  readonly remote: string;
  readonly updates: readonly PushRefUpdate[];
}

/** Parameters per remote command kind. */
export interface RemoteCommandParams {
  'remote.add': RemoteAddParams;
  'remote.remove': RemoteRemoveParams;
  'remote.rename': RemoteRenameParams;
  'remote.setUrl': RemoteSetUrlParams;
  fetch: FetchRecordParams;
  pull: PullParams;
  push: PushParams;
  'push.tags': PushTagsParams;
  'push.delete': PushDeleteParams;
}

/** Result value per remote command kind. */
export interface RemoteCommandResults {
  'remote.add': Remote;
  'remote.remove': RemoteRemoveResult;
  'remote.rename': Remote;
  'remote.setUrl': RemoteSetUrlResult;
  fetch: FetchRecordResult;
  pull: PullResult;
  push: PushOutcome;
  'push.tags': PushRefsOutcome;
  'push.delete': PushRefsOutcome;
}
