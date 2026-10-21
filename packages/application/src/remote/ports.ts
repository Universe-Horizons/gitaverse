/**
 * The ports remote-services consume, declared consumer-side because `@git-averse/ports` has no
 * `remote` member, no `CredentialStorePort` and no merge/rebase ports yet (the 0.3/0.4 port
 * extension step). Each declaration is structurally identical to its implementation's own
 * (`git-cli-engine/src/remote/types.ts` of M-25, `adapter-credentials/src/types.ts` of M-26, a
 * subset of `git-cli-engine/src/rewrite/types.ts` of M-29), so the host passes those objects
 * unchanged; when the lead moves the types into ports this file becomes a re-export.
 */
import type { Oid, RepoPath, RepositoryInfo, Revspec } from '@git-averse/domain';
import type {
  AsyncResult,
  CallOptions,
  Release,
  Result,
  ResultStream,
  Secret,
} from '@git-averse/kernel';

// ---------------------------------------------------------------------------------------------
// Progress (M-25)
// ---------------------------------------------------------------------------------------------

/** A phase of a network operation (git's `--progress` meter titles), plus `other`. */
export type ProgressPhase =
  | 'enumerating'
  | 'counting'
  | 'compressing'
  | 'receiving'
  | 'resolving'
  | 'unpacking'
  | 'writing'
  | 'checkingOut'
  | 'connectivity'
  | 'filtering'
  | 'other';

/** Where a progress line came from: our git (`local`) or the server (`remote: ` sideband). */
export type ProgressSource = 'local' | 'remote';

/** One progress meter update (`Receiving objects:  40% (2/5)`). */
export interface ProgressUpdate {
  readonly kind: 'progress';
  readonly source: ProgressSource;
  readonly phase: ProgressPhase;
  readonly title: string;
  readonly current: number;
  readonly total: number | null;
  readonly percent: number | null;
  readonly bytes: number | null;
  readonly bytesPerSecond: number | null;
  readonly done: boolean;
}

/** A non-meter stderr line (ref summary, `remote:` text, hints), redacted. */
export interface ProgressMessage {
  readonly kind: 'message';
  readonly source: ProgressSource;
  readonly text: string;
}

/** What a network operation streams. */
export type ProgressEvent = ProgressUpdate | ProgressMessage;

/**
 * A running network command: progress events plus the typed `result`. It starts at once and
 * buffers progress, so an ignored stream never blocks git; `cancel()` (or the call's signal)
 * kills the process tree.
 */
export interface NetworkOperation<R> extends ResultStream<ProgressEvent> {
  readonly result: Promise<Result<R>>;
}

// ---------------------------------------------------------------------------------------------
// Askpass (M-25)
// ---------------------------------------------------------------------------------------------

/** What git or ssh asked for. */
export type AskpassKind = 'username' | 'password' | 'passphrase' | 'hostKey' | 'other';

/** One credential prompt relayed from git (or ssh). Every text is redacted. */
export interface AskpassRequest {
  readonly kind: AskpassKind;
  readonly prompt: string;
  readonly url?: string;
  readonly host?: string;
  readonly username?: string;
  readonly keyPath?: string;
}

/** Answers one prompt: a `Secret`, or `null` to decline. */
export type AskpassHandler = (
  request: AskpassRequest,
  o: { readonly signal: AbortSignal },
) => AsyncResult<Secret | null>;

/** A started askpass bridge: the environment for git and `release()`. */
export interface AskpassSession extends Release {
  readonly env: Readonly<Record<string, string>>;
  readonly pending: number;
}

/** What starts askpass sessions (`AskpassBridge` of M-25). */
export interface AskpassStarterPort {
  start(handler: AskpassHandler): AsyncResult<AskpassSession>;
}

// ---------------------------------------------------------------------------------------------
// Network options and remotes (M-25)
// ---------------------------------------------------------------------------------------------

/** Per-command proxy and TLS trust (F-084). Credentials never appear here. */
export interface ProxySettings {
  /** `http(s)://host:port` (or `socks5://`) without userinfo. */
  readonly url?: string;
  /** Comma-separated host list for `no_proxy`. */
  readonly noProxy?: string;
  /** Absolute path of a PEM bundle (`GIT_SSL_CAINFO`). */
  readonly caInfo?: string;
}

/** Options of every command that talks to a remote. */
export interface NetworkOptions extends CallOptions {
  readonly askpass?: Pick<AskpassSession, 'env' | 'pending'>;
  /** Kill after this long without output (ms); `Infinity` disables the watchdog. */
  readonly stallTimeoutMs?: number;
  readonly proxy?: ProxySettings;
}

/** A configured remote. URLs are redacted (`credentialsInUrl` tells). */
export interface Remote {
  readonly name: string;
  readonly fetchUrl: string | null;
  readonly pushUrls: readonly string[];
  readonly fetchRefspecs: readonly string[];
  readonly credentialsInUrl: boolean;
}

/** Input of `RemotePort.add`. */
export interface RemoteAddOptions {
  readonly name: string;
  readonly url: string;
  readonly noTags?: boolean;
}

/** Input of `RemotePort.setUrl`. */
export interface RemoteSetUrlOptions {
  readonly push?: boolean;
}

/** One ref advertised by a remote. */
export interface RemoteRef {
  readonly name: string;
  readonly oid: Oid;
  readonly peeled?: Oid;
  readonly symref?: string;
}

/** Options of `RemotePort.lsRemote`. */
export interface LsRemoteOptions extends NetworkOptions {
  readonly heads?: boolean;
  readonly tags?: boolean;
  readonly patterns?: readonly string[];
}

/** What `ls-remote` reported. */
export interface LsRemoteResult {
  readonly refs: readonly RemoteRef[];
  readonly head: string | null;
}

/** Input of `RemotePort.fetch`. */
export interface FetchOptions {
  readonly remotes: readonly string[] | 'all';
  readonly prune?: boolean;
  readonly pruneTags?: boolean;
  readonly tags?: boolean;
  readonly refspecs?: readonly string[];
  readonly depth?: number;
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

/** Outcome of a fetch: the local refs that changed. */
export interface FetchResult {
  readonly updates: readonly RefChange[];
}

/** An expected remote value for `--force-with-lease=<ref>:<expect>`. */
export interface Lease {
  readonly ref: string;
  readonly expect?: Oid | null;
}

/** Input of `RemotePort.push`. */
export interface PushOptions {
  readonly remote: string;
  readonly refspecs: readonly string[];
  readonly forceWithLease?: boolean | readonly Lease[];
  readonly forceIfIncludes?: boolean;
  readonly setUpstream?: boolean;
  readonly tags?: boolean;
  readonly followTags?: boolean;
  readonly delete?: boolean;
  readonly atomic?: boolean;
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
  readonly src: string | null;
  readonly dst: string;
  readonly status: PushRefStatus;
  readonly summary: string;
  readonly rejection?: PushRejection;
  readonly reason?: string;
}

/** Outcome of a push (rejections are an `Err` whose `details.updates` lists every ref). */
export interface PushResult {
  readonly updates: readonly PushRefUpdate[];
}

/** Partial-clone object filter. */
export type CloneFilter = 'blob:none' | 'tree:0' | { readonly blobLimitBytes: number };

/** Input of `RemotePort.clone`. */
export interface CloneOptions {
  readonly depth?: number;
  /** `--shallow-since`: Unix seconds. */
  readonly since?: number;
  readonly singleBranch?: boolean;
  readonly branch?: string;
  readonly filter?: CloneFilter;
  readonly sparsePaths?: readonly string[];
  readonly recurseSubmodules?: boolean;
  readonly bare?: boolean;
  readonly noCheckout?: boolean;
  readonly origin?: string;
  readonly noTags?: boolean;
  readonly lfsSkipSmudge?: boolean;
}

/** The clone strategies a clone combined. */
export type CloneKind = 'full' | 'shallow' | 'partial' | 'sparse' | 'bare';

/** Outcome of a clone. */
export interface CloneResult {
  readonly path: RepoPath;
  readonly kinds: readonly CloneKind[];
}

/** Git LFS facts read without running `git lfs`. */
export interface LfsStatus {
  readonly installed: boolean;
  readonly tracked: boolean;
  readonly patterns: readonly string[];
}

/** Remote operations over git (M-25's `RemotePort`). */
export interface RemotePort {
  list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Remote[]>;
  add(repo: RepositoryInfo, opts: RemoteAddOptions, o?: CallOptions): AsyncResult<Remote>;
  remove(repo: RepositoryInfo, name: string, o?: CallOptions): AsyncResult<void>;
  rename(repo: RepositoryInfo, from: string, to: string, o?: CallOptions): AsyncResult<Remote>;
  setUrl(
    repo: RepositoryInfo,
    name: string,
    url: string,
    opts?: RemoteSetUrlOptions,
    o?: CallOptions,
  ): AsyncResult<Remote>;
  lsRemote(
    repo: RepositoryInfo | null,
    remoteOrUrl: string,
    o?: LsRemoteOptions,
  ): AsyncResult<LsRemoteResult>;
  fetch(
    repo: RepositoryInfo,
    opts: FetchOptions,
    o?: NetworkOptions,
  ): NetworkOperation<FetchResult>;
  push(repo: RepositoryInfo, opts: PushOptions, o?: NetworkOptions): NetworkOperation<PushResult>;
  clone(
    url: string,
    dest: string,
    opts?: CloneOptions,
    o?: NetworkOptions,
  ): NetworkOperation<CloneResult>;
  lfsStatus(repo: RepositoryInfo, o?: CallOptions): AsyncResult<LfsStatus>;
}

// ---------------------------------------------------------------------------------------------
// Credentials (M-26)
// ---------------------------------------------------------------------------------------------

/** The attributes of the git credential protocol this core uses. */
export interface GitCredential {
  readonly protocol: string;
  readonly host: string;
  readonly path?: string;
  readonly username?: string;
  readonly password?: Secret;
  readonly passwordExpiryUtc?: number;
  readonly oauthRefreshToken?: Secret;
}

/** Where credentials for remote operations come from and go to (M-26). */
export interface CredentialStorePort {
  fill(url: string, o?: CallOptions): AsyncResult<GitCredential | null>;
  approve(cred: GitCredential, o?: CallOptions): AsyncResult<void>;
  reject(cred: GitCredential, o?: CallOptions): AsyncResult<void>;
  forgetAll(o?: CallOptions): AsyncResult<void>;
}

// ---------------------------------------------------------------------------------------------
// Merge and rebase for pull (subset of M-29's MergePort / RebasePort)
// ---------------------------------------------------------------------------------------------

/**
 * What a merge or rebase reported: `fastForward`, `merged`, `upToDate`, `completed`, `squashed`
 * or `stopped` (conflicts; then the operation is in progress and `conflicts` lists the paths).
 */
export interface PullIntegrationOutcome {
  readonly status: string;
  readonly head?: Oid | null;
  readonly conflicts?: readonly unknown[];
  readonly autostash?: 'applied' | 'conflicted';
}

/** `git merge` (M-29's `MergePort.merge`). */
export interface PullMergePort {
  merge(
    repo: RepositoryInfo,
    opts: { readonly source: Revspec; readonly ff: 'auto' | 'only' | 'no' },
    o?: CallOptions,
  ): AsyncResult<PullIntegrationOutcome>;
}

/** `git rebase` (M-29's `RebasePort.start`). */
export interface PullRebasePort {
  start(
    repo: RepositoryInfo,
    opts: {
      readonly upstream?: Revspec;
      readonly autostash?: boolean;
      readonly rebaseMerges?: boolean | 'rebase-cousins';
    },
    o?: CallOptions,
  ): AsyncResult<PullIntegrationOutcome>;
}
