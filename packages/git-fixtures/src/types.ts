import type { ObjectFormat } from '@git-averse/domain';

/** The observable part of a repository: what a correct engine must report identically. */
export interface ObservableState {
  /** `branch` (on a born branch), `unborn` (branch without commits) or `detached`. */
  readonly head: { readonly kind: string; readonly ref?: string; readonly oid?: string };
  /** Every ref (`refs/...`) to the object it points at (annotated tags point at the tag object). */
  readonly refs: Record<string, string>;
  /** `git ls-files -s` entries: `<mode> <oid> <stage>\t<path>`; empty for bare repositories. */
  readonly index: readonly string[];
  /** Path to the blob id of the raw worktree bytes of every tracked, existing, non-gitlink file. */
  readonly trackedHashes: Record<string, string>;
}

export interface ScenarioCommit {
  readonly oid: string;
  readonly parents: readonly string[];
  readonly tree: string;
  readonly author: { readonly name: string; readonly email: string; readonly time: number };
  readonly committer: { readonly name: string; readonly email: string; readonly time: number };
  readonly message: string;
}

export interface ScenarioTag {
  readonly name: string;
  /** Object the ref points at (the tag object when annotated). */
  readonly oid: string;
  /** The commit the tag finally points at. */
  readonly target: string;
  readonly annotated: boolean;
}

export interface ScenarioStash {
  readonly ref: string;
  readonly oid: string;
  readonly message: string;
}

export interface ScenarioWorktree {
  readonly path: string;
  readonly head?: string;
  readonly branch?: string;
  readonly detached: boolean;
  readonly bare: boolean;
  readonly locked: boolean;
}

export interface ScenarioTreeEntry {
  readonly mode: string;
  readonly type: string;
  readonly oid: string;
}

/**
 * A plain-data description of a built repository. In-memory fakes load it, so a contract suite
 * can bind the same scenario to real git and to the fake.
 */
export interface ScenarioData {
  readonly objectFormat: ObjectFormat;
  readonly bare: boolean;
  readonly shallow: boolean;
  readonly labels: Record<string, string>;
  readonly state: ObservableState;
  readonly commits: readonly ScenarioCommit[];
  readonly tags: readonly ScenarioTag[];
  readonly stashes: readonly ScenarioStash[];
  readonly worktrees: readonly ScenarioWorktree[];
  /** Gitlinks of the index: submodule path and the commit recorded there. */
  readonly submodules: readonly { readonly path: string; readonly oid: string }[];
  readonly remotes: Record<string, string>;
  /** Files of the HEAD tree (empty when unborn). */
  readonly headTree: Record<string, ScenarioTreeEntry>;
}

export interface GitCallResult {
  readonly stdout: Uint8Array;
  readonly stderr: string;
  readonly code: number;
}

export interface GitCallOptions {
  readonly stdin?: string;
  readonly cwd?: string;
  /**
   * Return the result instead of throwing on a non-zero exit status. Use it when the command is
   * expected to fail (or may fail) and the test inspects `code` and `stderr`.
   */
  readonly expectFail?: boolean;
}

/** A built repository (the worktree, or the bare directory for bare repositories). */
export interface Repo {
  readonly path: string;
  readonly gitDir: string;
  readonly commonDir: string;
  readonly env: Readonly<Record<string, string>>;
  /** Additive: the git executable the fixture environment uses. */
  readonly gitExecutable: string;
  /** Additive: object format of this repository. */
  readonly objectFormat: ObjectFormat;
  /** Additive: true for bare repositories. */
  readonly bare: boolean;
  /** Additive: remote name to the on-disk path of the bare repository created by `remote()`. */
  readonly remotes: Readonly<Record<string, string>>;
  /** Object id of a commit label given to `commit`, `merge`, `conflict` or `submodule`. */
  oid(label: string): string;
  git(args: readonly string[], o?: GitCallOptions): Promise<GitCallResult>;
  writeFile(rel: string, content: string | Uint8Array): Promise<void>;
  deleteFile(rel: string): Promise<void>;
  state(): Promise<ObservableState>;
  snapshot(): Promise<ScenarioData>;
  /** Additive: next date of this repository's counter, for commits made outside the builder. */
  nextDate(): string;
  dispose(): Promise<void>;
}

/** Person identity for `commit({ author })`. */
export interface Person {
  readonly name: string;
  readonly email: string;
}
