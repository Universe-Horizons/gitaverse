/**
 * The git engine: a record of ports (interface segregation). Services depend on the narrowest
 * `Pick<GitEngine, ...>` they need; hosts compose engines (`createCompositeEngine`).
 */
import type { GraphSourcePort } from './graph.js';
import type {
  BlobPort,
  CommitLogPort,
  ConfigPort,
  DiffPort,
  FileHistoryPort,
  RefsPort,
  RepositoryDiscoveryPort,
  StatusPort,
} from './read-ports.js';
import type {
  BranchPort,
  CommitPort,
  HooksPort,
  MaintenancePort,
  RefUpdatePort,
  ResetPort,
  RevertPort,
  StashPort,
  SubmodulePort,
  TagPort,
  WorkingTreePort,
  WorktreePort,
} from './write-ports.js';

/** A git version (`git version 2.43.0.windows.1` → 2, 43, 0, raw string). */
export interface GitVersion {
  readonly major: number;
  readonly minor: number;
  readonly patch: number;
  /** The full version text after `git version `. */
  readonly raw: string;
}

/** What the installed git supports; engines adapt commands to it. */
export interface GitCapabilities {
  readonly version: GitVersion;
  /** `%(ahead-behind:<ref>)` in `for-each-ref` (git 2.41+). */
  readonly aheadBehindFormat: boolean;
  /** `--ref-format=reftable` repositories (git 2.45+). */
  readonly reftable: boolean;
  /** The built-in fsmonitor daemon (Windows/macOS). */
  readonly fsmonitorBuiltin: boolean;
  /** Cone-mode sparse checkout. */
  readonly sparseCone: boolean;
  /** Absolute path of the git executable. */
  readonly executable: string;
}

/**
 * Every port an engine may provide. Read ports are required; write ports are optional so a
 * read-only (or partial, e.g. a gix accelerator) engine is still a `GitEngine`. Later waves add
 * optional members (0.3: `remote`; 0.4: `merge`, `rebase`, `cherryPick`, `sequencer`,
 * `conflicts`; 0.6: `blame`, `lfs`).
 */
export interface GitEngine {
  readonly capabilities: GitCapabilities;
  readonly discovery: RepositoryDiscoveryPort;
  readonly graph: GraphSourcePort;
  readonly log: CommitLogPort;
  readonly refs: RefsPort;
  readonly status: StatusPort;
  readonly diff: DiffPort;
  readonly blob: BlobPort;
  readonly history: FileHistoryPort;
  readonly config: ConfigPort;
  readonly workingTree?: WorkingTreePort;
  readonly commit?: CommitPort;
  readonly branch?: BranchPort;
  readonly tag?: TagPort;
  readonly stash?: StashPort;
  readonly reset?: ResetPort;
  readonly revert?: RevertPort;
  readonly refUpdate?: RefUpdatePort;
  readonly worktree?: WorktreePort;
  readonly submodule?: SubmodulePort;
  readonly hooks?: HooksPort;
  readonly maintenance?: MaintenancePort;
  /** Releases processes and pools; idempotent and never rejects. */
  dispose(): Promise<void>;
}

/** The read side of an engine (what `git-cli-engine/read` and `InMemoryReadModel` implement). */
export type ReadEngine = Required<
  Pick<
    GitEngine,
    | 'discovery'
    | 'graph'
    | 'log'
    | 'refs'
    | 'status'
    | 'diff'
    | 'blob'
    | 'history'
    | 'config'
    | 'capabilities'
  >
>;

/** The Round 1 write side of an engine (what `git-cli-engine/write` implements). */
export type WriteEngine = Required<
  Pick<
    GitEngine,
    | 'workingTree'
    | 'commit'
    | 'branch'
    | 'tag'
    | 'stash'
    | 'reset'
    | 'revert'
    | 'refUpdate'
    | 'worktree'
    | 'submodule'
    | 'hooks'
    | 'maintenance'
  >
>;

/**
 * Narrows `engine` to one that provides port `key`; callers return `Unsupported` otherwise.
 * Pure: reads one property (`undefined` and `null` count as absent), never throws.
 */
export function engineHas<K extends keyof GitEngine>(
  engine: GitEngine,
  key: K,
): engine is GitEngine & Required<Pick<GitEngine, K>> {
  const member: unknown = engine[key];
  // `null` is not a valid member value, but untyped composition could produce it.
  return member !== undefined && member !== null;
}
