/**
 * Public types of the remote engine: `RemotePort` (architecture.md §5, implementation-plan.md
 * M-25), its option and result records, progress events and network operations.
 *
 * The port is declared here because `@git-averse/ports` has no `remote` member yet (see the
 * module comment in `index.ts`); every type is plain, immutable data except the operation
 * handles, which have behaviour (iteration, cancellation).
 */
import type { Oid, RepoPath, RepositoryInfo } from '@git-averse/domain';
import type {
  AsyncResult,
  CallOptions,
  Release,
  Result,
  ResultStream,
  Secret,
} from '@git-averse/kernel';

// ---------------------------------------------------------------------------------------------
// Progress
// ---------------------------------------------------------------------------------------------

/** The phases git reports with `--progress` (see `progress.c` titles), plus `other`. */
export const progressPhases = [
  'enumerating',
  'counting',
  'compressing',
  'receiving',
  'resolving',
  'unpacking',
  'writing',
  'checkingOut',
  'connectivity',
  'filtering',
  'other',
] as const;

/** A phase of a network operation. */
export type ProgressPhase = (typeof progressPhases)[number];

/** Where a progress line came from: our git (`local`) or the server (`remote: ` sideband). */
export type ProgressSource = 'local' | 'remote';

/** One progress meter update (`Receiving objects:  40% (2/5), 1.20 MiB | 600.00 KiB/s`). */
export interface ProgressUpdate {
  readonly kind: 'progress';
  readonly source: ProgressSource;
  readonly phase: ProgressPhase;
  /** The meter title as git printed it (`Receiving objects`). */
  readonly title: string;
  readonly current: number;
  /** `null` for count-only meters (`Enumerating objects: 5`). */
  readonly total: number | null;
  /** 0..100 when git printed a percentage. */
  readonly percent: number | null;
  /** Transferred bytes when git printed a throughput (`1.20 MiB`), else `null`. */
  readonly bytes: number | null;
  /** Throughput in bytes per second when printed, else `null`. */
  readonly bytesPerSecond: number | null;
  /** True for the final line of a meter (`, done.`). */
  readonly done: boolean;
}

/** A non-meter line on stderr (ref summary, `remote:` text, hints, warnings); redacted. */
export interface ProgressMessage {
  readonly kind: 'message';
  readonly source: ProgressSource;
  readonly text: string;
}

/** What a network operation streams. */
export type ProgressEvent = ProgressUpdate | ProgressMessage;

/**
 * A running network command: a stream of {@link ProgressEvent}s plus its typed `result`.
 *
 * The command starts at once, whether or not the stream is iterated: progress is buffered in a
 * bounded queue that coalesces meter updates (messages are kept), so an ignored stream never
 * blocks git. `result` settles when git has exited and the outcome was interpreted.
 * `cancel()` (or breaking out of iteration, or the call's signal) kills the process tree
 * (cancellation class `kill`); `completion` is then `Err(Cancelled)` and `result` is
 * `Err(Cancelled)` unless git had already finished.
 */
export interface NetworkOperation<R> extends ResultStream<ProgressEvent> {
  readonly result: Promise<Result<R>>;
}

// ---------------------------------------------------------------------------------------------
// Askpass
// ---------------------------------------------------------------------------------------------

/** What git or ssh asked for. */
export type AskpassKind = 'username' | 'password' | 'passphrase' | 'hostKey' | 'other';

/** One credential prompt relayed from git (or ssh) through the askpass helper. */
export interface AskpassRequest {
  readonly kind: AskpassKind;
  /** The prompt text, redacted (URL credentials removed), at most 4 KiB. */
  readonly prompt: string;
  /** The URL from `Username for '<url>'` / `Password for '<url>'`, redacted. */
  readonly url?: string;
  /** Host name parsed from `url`, or from `user@host's password:`. */
  readonly host?: string;
  /** User name from `Password for 'https://user@host'` or `user@host's password:`. */
  readonly username?: string;
  /** Key file from `Enter passphrase for key '<path>':`. */
  readonly keyPath?: string;
}

/**
 * Answers one prompt: `Ok(secret)` to answer, `Ok(null)` to decline (git then fails with
 * `AuthFailed`), `Err` likewise declines. The signal aborts when the session is released, the
 * helper disconnects or the request timed out.
 */
export type AskpassHandler = (
  request: AskpassRequest,
  o: { readonly signal: AbortSignal },
) => AsyncResult<Secret | null>;

/**
 * A started askpass bridge: the environment to give git (via `NetworkOptions.askpass`) and a
 * `release()` that stops the listener and deletes the helper files. `pending` is the number of
 * prompts waiting for the handler (the network watchdog never kills while one is pending).
 */
export interface AskpassSession extends Release {
  readonly env: Readonly<Record<string, string>>;
  readonly pending: number;
}

// ---------------------------------------------------------------------------------------------
// Options shared by network commands
// ---------------------------------------------------------------------------------------------

/** Per-command proxy and TLS trust (F-084). Credentials never appear here (askpass asks). */
export interface ProxySettings {
  /** `http(s)://host:port` without userinfo; sets `http_proxy` and `https_proxy`. */
  readonly url?: string;
  /** Comma-separated host list for `no_proxy`. */
  readonly noProxy?: string;
  /** Absolute path of a PEM bundle; sets `GIT_SSL_CAINFO`. */
  readonly caInfo?: string;
}

/** Options of every command that talks to a remote. */
export interface NetworkOptions extends CallOptions {
  /** Credential prompts go to this session (from `AskpassBridge.start`). */
  readonly askpass?: Pick<AskpassSession, 'env' | 'pending'>;
  /**
   * Kill the command when neither stdout nor stderr produced anything for this long (ms) and
   * no askpass prompt is pending: `Err(Timeout)` with `details.reason: 'networkStalled'`.
   * Default: the engine's `stallTimeoutMs` (120 000). `Infinity` disables the watchdog.
   */
  readonly stallTimeoutMs?: number;
  readonly proxy?: ProxySettings;
}

// ---------------------------------------------------------------------------------------------
// Remotes
// ---------------------------------------------------------------------------------------------

/** A configured remote (`remote.<name>.*`). URLs are redacted (`credentialsInUrl` tells). */
export interface Remote {
  readonly name: string;
  /** `remote.<name>.url`, or `null` when only push URLs are configured. */
  readonly fetchUrl: string | null;
  /** `remote.<name>.pushurl` values; empty when pushes go to `fetchUrl`. */
  readonly pushUrls: readonly string[];
  readonly fetchRefspecs: readonly string[];
  /** True when a configured URL embeds userinfo (redacted in the URLs above). */
  readonly credentialsInUrl: boolean;
}

/** Input of `RemotePort.add`. */
export interface RemoteAddOptions {
  readonly name: string;
  readonly url: string;
  /** `--no-tags`: never fetch tags from this remote. */
  readonly noTags?: boolean;
}

/** Input of `RemotePort.setUrl`. */
export interface RemoteSetUrlOptions {
  /** Change the push URL (`--push`) instead of the fetch URL. */
  readonly push?: boolean;
}

/** One ref advertised by a remote. */
export interface RemoteRef {
  /** Full name (`refs/heads/main`) or `HEAD`. */
  readonly name: string;
  readonly oid: Oid;
  /** The commit an annotated tag points at (from the `^{}` line). */
  readonly peeled?: Oid;
  /** Target of a symbolic ref (`HEAD` → `refs/heads/main`) when advertised. */
  readonly symref?: string;
}

/** Options of `RemotePort.lsRemote`. */
export interface LsRemoteOptions extends NetworkOptions {
  readonly heads?: boolean;
  readonly tags?: boolean;
  /** Ref patterns (`refs/heads/feat*`, `main`), matched by git from the tail. */
  readonly patterns?: readonly string[];
}

/** What `ls-remote` reported. */
export interface LsRemoteResult {
  readonly refs: readonly RemoteRef[];
  /** Where the remote HEAD points (`refs/heads/main`), when advertised. */
  readonly head: string | null;
}

/** Input of `RemotePort.fetch`. */
export interface FetchOptions {
  /** One or more remote names, or every remote (`--all`). */
  readonly remotes: readonly string[] | 'all';
  /** `--prune`: delete remote-tracking refs that no longer exist on the remote (F-082). */
  readonly prune?: boolean;
  /** `--prune-tags` (with `prune`): also delete local tags gone from the remote. */
  readonly pruneTags?: boolean;
  /** `true`: `--tags`; `false`: `--no-tags`; omitted: git's default. */
  readonly tags?: boolean;
  /** Explicit refspecs (only with a single remote). */
  readonly refspecs?: readonly string[];
  /** `--depth=<n>` (shallow fetch). */
  readonly depth?: number;
  /** `--unshallow`. */
  readonly unshallow?: boolean;
}

/** How a ref changed in the local repository. */
export type RefChangeKind = 'created' | 'updated' | 'deleted';

/** One local ref that a fetch or push created, moved or deleted. */
export interface RefChange {
  readonly ref: string;
  readonly kind: RefChangeKind;
  readonly from: Oid | null;
  readonly to: Oid | null;
}

/** Outcome of a fetch: the local refs that changed (from before/after snapshots). */
export interface FetchResult {
  readonly updates: readonly RefChange[];
}

/** An expected remote value for `--force-with-lease=<ref>:<expect>`. */
export interface Lease {
  /** Remote ref (`refs/heads/main` or `main`). */
  readonly ref: string;
  /** Required current value; `null` requires the ref to be absent; omitted: tracking ref. */
  readonly expect?: Oid | null;
}

/** Input of `RemotePort.push`. */
export interface PushOptions {
  readonly remote: string;
  /** Refspecs (`main`, `HEAD:refs/heads/x`, `+a:b`, `:gone`); may be empty with `tags`. */
  readonly refspecs: readonly string[];
  /** `true`: `--force-with-lease` (expect the remote-tracking ref); or explicit leases. */
  readonly forceWithLease?: boolean | readonly Lease[];
  /** `--force-if-includes` (with a lease). */
  readonly forceIfIncludes?: boolean;
  /** `-u`: record the upstream of each pushed branch. */
  readonly setUpstream?: boolean;
  /** `--tags`: push every tag as well. */
  readonly tags?: boolean;
  /** `--follow-tags`: push annotated tags reachable from the pushed commits. */
  readonly followTags?: boolean;
  /** `--delete`: the refspecs name remote refs to delete. */
  readonly delete?: boolean;
  /** `--atomic`: all refs or none. */
  readonly atomic?: boolean;
  /** `--no-verify`: skip the `pre-push` hook. */
  readonly noVerify?: boolean;
}

/** Status of one ref in a push (git's porcelain flag). */
export type PushRefStatus =
  'fastForward' | 'forced' | 'created' | 'deleted' | 'upToDate' | 'rejected';

/** Why the remote or git refused one ref. */
export type PushRejection =
  'staleInfo' | 'nonFastForward' | 'fetchFirst' | 'alreadyExists' | 'remoteRejected' | 'other';

/** One line of `git push --porcelain`. */
export interface PushRefUpdate {
  /** Local side (`refs/heads/main`, `HEAD`), `null` for a deletion. */
  readonly src: string | null;
  readonly dst: string;
  readonly status: PushRefStatus;
  /** `abc..def` / `abc...def` summary or the bracketed text. */
  readonly summary: string;
  readonly rejection?: PushRejection;
  /** Reason in parentheses (`stale info`, `pre-receive hook declined`). */
  readonly reason?: string;
}

/**
 * Outcome of a push. When some refs were rejected the operation's `result` is an `Err`
 * (`StaleInfo`, `NonFastForward`, `HookRejected`, ...) whose `details.updates` lists every ref
 * (the accepted ones were pushed: git does not roll back without `atomic`).
 */
export interface PushResult {
  readonly updates: readonly PushRefUpdate[];
}

/** Partial-clone object filter. */
export type CloneFilter = 'blob:none' | 'tree:0' | { readonly blobLimitBytes: number };

/** Input of `RemotePort.clone`. */
export interface CloneOptions {
  /** `--depth=<n>`. */
  readonly depth?: number;
  /** `--shallow-since`: Unix seconds. */
  readonly since?: number;
  readonly singleBranch?: boolean;
  /** `--branch=<name>`: branch or tag to check out. */
  readonly branch?: string;
  /** Partial clone (`blob:none` = blobless). */
  readonly filter?: CloneFilter;
  /** Sparse checkout in cone mode with these directories (repository-relative). */
  readonly sparsePaths?: readonly string[];
  readonly recurseSubmodules?: boolean;
  readonly bare?: boolean;
  readonly noCheckout?: boolean;
  /** Name of the remote (`--origin`), default `origin`. */
  readonly origin?: string;
  readonly noTags?: boolean;
  /** `GIT_LFS_SKIP_SMUDGE=1`: leave LFS pointer files instead of downloading content. */
  readonly lfsSkipSmudge?: boolean;
}

/** The clone strategies a clone combined (Strategy pattern, see `clone.ts`). */
export type CloneKind = 'full' | 'shallow' | 'partial' | 'sparse' | 'bare';

/** Outcome of a clone. */
export interface CloneResult {
  /** The new repository (worktree root, or the bare directory). */
  readonly path: RepoPath;
  readonly kinds: readonly CloneKind[];
}

/** What the engine can tell about Git LFS in a repository without running `git lfs`. */
export interface LfsStatus {
  /** The LFS filter is configured (`filter.lfs.process` or `filter.lfs.smudge`). */
  readonly installed: boolean;
  /** The worktree's root `.gitattributes` routes paths through `filter=lfs`. */
  readonly tracked: boolean;
  /** The `filter=lfs` patterns of that `.gitattributes`. */
  readonly patterns: readonly string[];
}

/**
 * Remote operations over the git CLI (F-068 basics, F-071–F-073, F-076–F-082, F-084).
 *
 * Network commands (`lsRemote`, `fetch`, `push`, `clone`) run with cancellation class `kill`,
 * honour `NetworkOptions` (askpass, watchdog, proxy) and, when killed, apply the stale lock
 * policy: lock files that appeared after the spawn inside the command's scope are removed once
 * the process tree is gone; pre-existing locks are never touched. Configuration commands
 * (`add`, `remove`, `rename`, `setUrl`) are local writes (`queued-only`).
 */
export interface RemotePort {
  /** Remotes in configuration order. */
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Remote[]>;
  /**
   * `git remote add`.
   * @returns Err with InvalidArgument (bad name, URL with credentials or a forbidden
   * transport) or PreconditionFailed (`reason: 'alreadyExists'`).
   */
  add(repo: RepositoryInfo, opts: RemoteAddOptions, o?: CallOptions): AsyncResult<Remote>;
  /** `git remote remove` (also deletes its remote-tracking refs). Err NotFound when absent. */
  remove(repo: RepositoryInfo, name: string, o?: CallOptions): AsyncResult<void>;
  /** `git remote rename` (moves refs and upstream configuration). */
  rename(repo: RepositoryInfo, from: string, to: string, o?: CallOptions): AsyncResult<Remote>;
  /** `git remote set-url [--push]`. */
  setUrl(
    repo: RepositoryInfo,
    name: string,
    url: string,
    opts?: RemoteSetUrlOptions,
    o?: CallOptions,
  ): AsyncResult<Remote>;
  /**
   * `git ls-remote --symref` against a remote name (needs `repo`) or a URL (`repo` may be
   * `null`).
   */
  lsRemote(
    repo: RepositoryInfo | null,
    remoteOrUrl: string,
    o?: LsRemoteOptions,
  ): AsyncResult<LsRemoteResult>;
  /** `git fetch --progress`. */
  fetch(
    repo: RepositoryInfo,
    opts: FetchOptions,
    o?: NetworkOptions,
  ): NetworkOperation<FetchResult>;
  /** `git push --progress --porcelain`. */
  push(repo: RepositoryInfo, opts: PushOptions, o?: NetworkOptions): NetworkOperation<PushResult>;
  /**
   * `git clone --progress` into `dest` (absolute; missing or an empty directory). A failed or
   * killed clone removes what it created.
   */
  clone(
    url: string,
    dest: string,
    opts?: CloneOptions,
    o?: NetworkOptions,
  ): NetworkOperation<CloneResult>;
  /** Additive (LFS basics): whether LFS is configured and used, read without `git lfs`. */
  lfsStatus(repo: RepositoryInfo, o?: CallOptions): AsyncResult<LfsStatus>;
}

/** What {@link createGitCliRemoteEngine} returns (see the module comment, deviation 1). */
export interface RemoteEngine {
  readonly remote: RemotePort;
}
