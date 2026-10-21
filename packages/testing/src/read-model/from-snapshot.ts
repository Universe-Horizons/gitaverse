/**
 * Converts a `RepoFixture.snapshot()` (git-fixtures) into {@link ScenarioData}, so a contract
 * suite can bind real git and the in-memory read model to the same scenario. The input type
 * is declared structurally: this package may not import git-fixtures.
 */
import {
  nullOid,
  unsafeOid,
  unsafeRefName,
  unsafeRepoId,
  unsafeRepoPath,
  type Commit,
  type ConfigEntry,
  type HeadState,
  type ObjectFormat,
  type Ref,
  type StashRef,
  type Worktree,
  type WorkingTreeStatus,
} from '@git-averse/domain';

import { splitMessage } from './git-objects.js';
import type { ScenarioData } from './scenario-data.js';

interface SnapshotPerson {
  readonly name: string;
  readonly email: string;
  readonly time: number;
}

/** The parts of git-fixtures' `ScenarioData` this converter reads (structurally compatible). */
export interface FixtureSnapshot {
  readonly objectFormat: ObjectFormat;
  readonly bare: boolean;
  readonly shallow: boolean;
  readonly state: {
    readonly head: { readonly kind: string; readonly ref?: string; readonly oid?: string };
    readonly refs: Readonly<Record<string, string>>;
  };
  readonly commits: readonly {
    readonly oid: string;
    readonly parents: readonly string[];
    readonly tree: string;
    readonly author: SnapshotPerson;
    readonly committer: SnapshotPerson;
    readonly message: string;
  }[];
  readonly tags: readonly {
    readonly name: string;
    readonly oid: string;
    readonly target: string;
    readonly annotated: boolean;
  }[];
  readonly stashes: readonly {
    readonly ref: string;
    readonly oid: string;
    readonly message: string;
  }[];
  readonly worktrees: readonly {
    readonly path: string;
    readonly head?: string;
    readonly branch?: string;
    readonly detached: boolean;
    readonly bare: boolean;
    readonly locked: boolean;
  }[];
}

/** Where the snapshotted repository lives (git-fixtures' `Repo` satisfies it). */
export interface SnapshotLocation {
  readonly path: string;
  readonly gitDir: string;
  readonly commonDir: string;
}

/** Data the snapshot does not contain, supplied by the caller. */
export interface FromSnapshotOptions {
  /** `RepositoryInfo.id`; default `fixture:<commonDir>`. */
  readonly id?: string;
  /** File contents keyed `"<commitOid>:<path>"` (see {@link ScenarioData.blobs}). */
  readonly blobs?: Readonly<Record<string, Uint8Array>>;
  readonly config?: readonly ConfigEntry[];
  /** Status fields to use instead of the defaults (no entries, no operation). */
  readonly status?: Partial<WorkingTreeStatus>;
  /** Stash entries with their real base/index commits (the snapshot has only the stash oid). */
  readonly stashes?: readonly StashRef[];
  /** Upstream and tracking data per branch name, merged into the refs. */
  readonly refOverrides?: Readonly<Record<string, Partial<Ref>>>;
}

function toCommit(c: FixtureSnapshot['commits'][number]): Commit {
  const { subject, body } = splitMessage(c.message);
  return {
    oid: unsafeOid(c.oid),
    tree: unsafeOid(c.tree),
    parents: c.parents.map(unsafeOid),
    // Fixture dates are pinned to UTC (+0000).
    author: { name: c.author.name, email: c.author.email, time: c.author.time, offsetMinutes: 0 },
    committer: {
      name: c.committer.name,
      email: c.committer.email,
      time: c.committer.time,
      offsetMinutes: 0,
    },
    subject,
    body,
  };
}

function toHead(h: FixtureSnapshot['state']['head']): HeadState {
  const ref = h.ref === undefined ? {} : { ref: unsafeRefName(h.ref) };
  const oid = h.oid === undefined ? {} : { oid: unsafeOid(h.oid) };
  const kind = h.kind === 'branch' || h.kind === 'detached' ? h.kind : 'unborn';
  return { kind, ...ref, ...oid };
}

/** Converts a fixture snapshot; see {@link FromSnapshotOptions} for what must be supplied. */
export function scenarioFromSnapshot(
  snapshot: FixtureSnapshot,
  location: SnapshotLocation,
  opts: FromSnapshotOptions = {},
): ScenarioData {
  const commits = snapshot.commits.map(toCommit);
  const head = toHead(snapshot.state.head);
  const tags = new Map(snapshot.tags.map((t) => [`refs/tags/${t.name}`, t]));
  const refs: Ref[] = Object.entries(snapshot.state.refs)
    .map(([name, oid]): Ref => {
      const tag = tags.get(name);
      const override = opts.refOverrides?.[name] ?? {};
      return {
        name: unsafeRefName(name),
        oid: unsafeOid(oid),
        objectType: tag?.annotated === true ? 'tag' : 'commit',
        ...(tag?.annotated === true ? { peeled: unsafeOid(tag.target) } : {}),
        isHead: head.kind === 'branch' && head.ref === name,
        ...override,
      };
    })
    .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
  const byOid = new Map(commits.map((c) => [c.oid, c]));
  const none = nullOid(snapshot.objectFormat);
  const stashes =
    opts.stashes?.slice() ??
    snapshot.stashes.map((s, i): StashRef => {
      const oid = unsafeOid(s.oid);
      const parents = byOid.get(oid)?.parents ?? [];
      const index = Number(/\{(\d+)\}/.exec(s.ref)?.[1] ?? String(i));
      return {
        index,
        oid,
        baseOid: parents[0] ?? none,
        indexOid: parents[1] ?? none,
        ...(parents[2] === undefined ? {} : { untrackedOid: parents[2] }),
        message: s.message,
        time: byOid.get(oid)?.committer.time ?? 0,
      };
    });
  const worktrees = snapshot.worktrees.map((w, i): Worktree => ({
    path: unsafeRepoPath(w.path),
    ...(w.head === undefined ? {} : { head: unsafeOid(w.head) }),
    ...(w.branch === undefined ? {} : { branch: unsafeRefName(w.branch) }),
    isBare: w.bare,
    isDetached: w.detached,
    ...(w.locked ? { locked: {} } : {}),
    isMain: i === 0,
  }));
  const status: WorkingTreeStatus = {
    head,
    entries: [],
    ...(stashes.length > 0 ? { stashCount: stashes.length } : {}),
    operation: { kind: 'none' },
    untrackedMode: 'normal',
    truncated: false,
    ...opts.status,
  };
  return {
    repo: {
      id: unsafeRepoId(opts.id ?? `fixture:${location.commonDir.replace(/\s/g, '_')}`),
      worktree: snapshot.bare ? null : unsafeRepoPath(location.path),
      gitDir: unsafeRepoPath(location.gitDir),
      commonDir: unsafeRepoPath(location.commonDir),
      isBare: snapshot.bare,
      isShallow: snapshot.shallow,
      objectFormat: snapshot.objectFormat,
    },
    commits,
    refs,
    stashes,
    status,
    blobs: { ...opts.blobs },
    config: opts.config?.slice() ?? [],
    worktrees,
  };
}
