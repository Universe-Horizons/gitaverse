/**
 * Fluent builder of {@link ScenarioData} (Builder pattern). Object ids are computed as git
 * computes them (blobs, trees, commits, annotated tags), from counter-based dates, so a
 * scenario is deterministic and internally consistent.
 */
import {
  unsafeRefName,
  unsafeRepoId,
  unsafeRepoPath,
  type Commit,
  type ConfigEntry,
  type HeadState,
  type Identity,
  type ObjectFormat,
  type Oid,
  type Ref,
  type RepositoryOperationState,
  type Signature,
  type StashRef,
  type StatusEntry,
  type Worktree,
} from '@git-averse/domain';

import { toBytes, utf8 } from '../internal/bytes.js';

import { CommitIndex } from './commit-index.js';
import {
  buildTrees,
  commitId,
  commitMessage,
  formatOffset,
  objectId,
  splitMessage,
} from './git-objects.js';
import { blobKey, type ScenarioData } from './scenario-data.js';

/** File content in a builder step; `null` deletes the file. */
export type ScenarioFileContent = string | Uint8Array | null;

/** Options of {@link ScenarioBuilder.commit}. */
export interface ScenarioCommitOptions {
  /** Changes applied to the first parent's files. */
  readonly files?: Readonly<Record<string, ScenarioFileContent>>;
  /** Full message (`subject\n\nbody`); default: the label. */
  readonly message?: string;
  readonly author?: Identity;
  readonly committer?: Identity;
  /** Parent labels, branch names or oids; default: HEAD (none when unborn). */
  readonly parents?: readonly string[];
}

/** Options of {@link scenarioBuilder}. */
export interface ScenarioBuilderOptions {
  readonly objectFormat?: ObjectFormat;
  readonly bare?: boolean;
  /** Worktree root (or the bare repository directory); default `/repo`. */
  readonly path?: string;
  /** `RepositoryInfo.id`; default `scenario-repo`. */
  readonly id?: string;
  /** Name of the initial (unborn) branch; default `main`. */
  readonly initialBranch?: string;
  /** Unix seconds of the first date; default 2024-01-01T00:00:00Z (the fixture epoch). */
  readonly startTime?: number;
  /** Default author and committer; default `Fixture User <fixture@example.com>`. */
  readonly identity?: Identity;
}

/** Fluent scenario description; every step returns the builder. */
export interface ScenarioBuilder {
  commit(label: string, o?: ScenarioCommitOptions): ScenarioBuilder;
  /** Creates `refs/heads/<name>` at `at` (label, branch or oid; default HEAD). */
  branch(name: string, o?: { readonly at?: string; readonly checkout?: boolean }): ScenarioBuilder;
  /** Attaches HEAD to branch `target`, or detaches it at a label/oid. */
  checkout(target: string): ScenarioBuilder;
  /** Lightweight tag, or annotated when `message` is given. */
  tag(name: string, o?: { readonly at?: string; readonly message?: string }): ScenarioBuilder;
  /** A merge commit of HEAD and `from`; files of `from` are overlaid on HEAD's (no conflicts). */
  merge(
    label: string,
    from: string | readonly string[],
    o?: { readonly message?: string },
  ): ScenarioBuilder;
  /** Creates `refs/remotes/<remote>/<name>` at `at` (default HEAD). */
  remoteBranch(remote: string, name: string, o?: { readonly at?: string }): ScenarioBuilder;
  /** Sets the upstream of branch `name` to `refs/remotes/<remote>/<remoteBranch>`. */
  upstream(name: string, remote: string, remoteBranch?: string): ScenarioBuilder;
  /** A stash entry on top of HEAD whose worktree commit holds `files` changed. */
  stash(o: {
    readonly message?: string;
    readonly files: Readonly<Record<string, ScenarioFileContent>>;
  }): ScenarioBuilder;
  /** Staged content (overlaid on HEAD's files). */
  index(files: Readonly<Record<string, ScenarioFileContent>>): ScenarioBuilder;
  /** Worktree content (overlaid on the index). */
  worktree(files: Readonly<Record<string, ScenarioFileContent>>): ScenarioBuilder;
  /** Explicit status entries (replaces the derived ones). */
  statusEntries(entries: readonly StatusEntry[]): ScenarioBuilder;
  operation(state: RepositoryOperationState): ScenarioBuilder;
  config(key: string, value: string, scope?: ConfigEntry['scope']): ScenarioBuilder;
  /** A linked worktree at an absolute `path`. */
  linkedWorktree(
    path: string,
    o?: { readonly branch?: string; readonly detachAt?: string; readonly locked?: string },
  ): ScenarioBuilder;
  /** Object id of a commit label (throws for an unknown label). */
  oid(label: string): Oid;
  build(): ScenarioData;
}

const fixtureIdentity: Identity = { name: 'Fixture User', email: 'fixture@example.com' };
const fixtureEpoch = 1_704_067_200;
const dateStep = 60;

type Files = Map<string, Uint8Array>;

class Builder implements ScenarioBuilder {
  readonly #format: ObjectFormat;
  readonly #bare: boolean;
  readonly #path: string;
  readonly #id: string;
  readonly #identity: Identity;
  #time: number;
  readonly #labels = new Map<string, Oid>();
  readonly #commits: Commit[] = [];
  readonly #files = new Map<Oid, Files>();
  readonly #branches = new Map<string, Oid>();
  readonly #remotes = new Map<string, Oid>();
  readonly #upstreams = new Map<string, string>();
  readonly #tags = new Map<
    string,
    { readonly oid: Oid; readonly peeled?: Oid; readonly ref: Ref['annotation'] }
  >();
  readonly #stashes: StashRef[] = [];
  readonly #stashFiles = new Map<Oid, Files>();
  #head:
    | { readonly kind: 'branch'; readonly name: string }
    | { readonly kind: 'detached'; readonly oid: Oid };
  #index: Map<string, ScenarioFileContent> | undefined;
  #worktree: Map<string, ScenarioFileContent> | undefined;
  #entries: readonly StatusEntry[] | undefined;
  #operation: RepositoryOperationState = { kind: 'none' };
  readonly #config: ConfigEntry[] = [];
  readonly #linked: Worktree[] = [];

  constructor(o: ScenarioBuilderOptions) {
    this.#format = o.objectFormat ?? 'sha1';
    this.#bare = o.bare === true;
    this.#path = o.path ?? '/repo';
    this.#id = o.id ?? 'scenario-repo';
    this.#identity = o.identity ?? fixtureIdentity;
    this.#time = o.startTime ?? fixtureEpoch;
    this.#head = { kind: 'branch', name: o.initialBranch ?? 'main' };
  }

  #nextSignature(who: Identity | undefined): Signature {
    return { ...(who ?? this.#identity), time: this.#time, offsetMinutes: 0 };
  }

  #headOid(): Oid | undefined {
    return this.#head.kind === 'detached' ? this.#head.oid : this.#branches.get(this.#head.name);
  }

  #rev(x: string): Oid {
    const oid =
      this.#labels.get(x) ??
      this.#branches.get(x.replace(/^refs\/heads\//, '')) ??
      this.#remotes.get(x.replace(/^refs\/remotes\//, '')) ??
      this.#tags.get(x.replace(/^refs\/tags\//, ''))?.peeled ??
      this.#tags.get(x.replace(/^refs\/tags\//, ''))?.oid ??
      (x === 'HEAD' ? this.#headOid() : undefined) ??
      this.#commits.find((c) => c.oid === x)?.oid;
    if (oid === undefined)
      throw new RangeError(`scenarioBuilder: unknown revision ${JSON.stringify(x)}`);
    return oid;
  }

  #apply(
    base: Files,
    changes:
      Readonly<Record<string, ScenarioFileContent>> | ReadonlyMap<string, ScenarioFileContent>,
  ): Files {
    const out = new Map(base);
    const entries: [string, ScenarioFileContent][] = isMap(changes)
      ? [...changes.entries()]
      : Object.entries(changes);
    for (const [path, content] of entries) {
      if (content === null) out.delete(path);
      else out.set(path, toBytes(content));
    }
    return out;
  }

  #makeCommit(
    label: string | undefined,
    parents: readonly Oid[],
    files: Files,
    o: ScenarioCommitOptions,
  ): Oid {
    const trees = buildTrees(
      this.#format,
      new Map([...files].map(([p, content]) => [p, { content }])),
    );
    const tree = trees.get('')?.oid;
    if (tree === undefined) throw new Error('scenarioBuilder: root tree missing');
    const message = o.message ?? label ?? 'commit';
    const { subject, body } = splitMessage(message);
    const author = this.#nextSignature(o.author);
    const committer = this.#nextSignature(o.committer);
    this.#time += dateStep;
    const raw = commitMessage(subject, body);
    const oid = commitId(this.#format, { tree, parents, author, committer, message: raw });
    this.#commits.push({ oid, tree, parents: parents.slice(), author, committer, subject, body });
    this.#files.set(oid, files);
    if (label !== undefined) this.#labels.set(label, oid);
    return oid;
  }

  #advanceHead(oid: Oid): void {
    if (this.#head.kind === 'branch') this.#branches.set(this.#head.name, oid);
    else this.#head = { kind: 'detached', oid };
  }

  commit(label: string, o: ScenarioCommitOptions = {}): this {
    if (this.#labels.has(label)) throw new RangeError(`scenarioBuilder: duplicate label ${label}`);
    const head = this.#headOid();
    const parents =
      o.parents === undefined
        ? head === undefined
          ? []
          : [head]
        : o.parents.map((p) => this.#rev(p));
    const first = parents[0];
    const base =
      first === undefined
        ? new Map<string, Uint8Array>()
        : (this.#files.get(first) ?? new Map<string, Uint8Array>());
    const oid = this.#makeCommit(label, parents, this.#apply(base, o.files ?? {}), o);
    this.#advanceHead(oid);
    return this;
  }

  branch(name: string, o: { readonly at?: string; readonly checkout?: boolean } = {}): this {
    const at = o.at === undefined ? this.#headOid() : this.#rev(o.at);
    if (at === undefined) throw new RangeError(`scenarioBuilder: branch ${name} needs a commit`);
    this.#branches.set(name, at);
    if (o.checkout === true) this.#head = { kind: 'branch', name };
    return this;
  }

  checkout(target: string): this {
    const name = target.replace(/^refs\/heads\//, '');
    this.#head = this.#branches.has(name)
      ? { kind: 'branch', name }
      : { kind: 'detached', oid: this.#rev(target) };
    return this;
  }

  tag(name: string, o: { readonly at?: string; readonly message?: string } = {}): this {
    const target = o.at === undefined ? this.#headOid() : this.#rev(o.at);
    if (target === undefined) throw new RangeError(`scenarioBuilder: tag ${name} needs a commit`);
    if (o.message === undefined) {
      this.#tags.set(name, { oid: target, ref: undefined });
      return this;
    }
    const tagger = this.#nextSignature(undefined);
    this.#time += dateStep;
    const { subject, body } = splitMessage(o.message);
    const text =
      `object ${target}\ntype commit\ntag ${name}\n` +
      `tagger ${tagger.name} <${tagger.email}> ${String(tagger.time)} ${formatOffset(tagger.offsetMinutes)}\n\n` +
      commitMessage(subject, body);
    const oid = objectId(this.#format, 'tag', utf8(text));
    this.#tags.set(name, { oid, peeled: target, ref: { tagger, subject, body } });
    return this;
  }

  merge(
    label: string,
    from: string | readonly string[],
    o: { readonly message?: string } = {},
  ): this {
    const head = this.#headOid();
    if (head === undefined) throw new RangeError('scenarioBuilder: merge needs a commit on HEAD');
    const others = (typeof from === 'string' ? [from] : from).map((f) => this.#rev(f));
    let files = this.#files.get(head) ?? new Map<string, Uint8Array>();
    for (const other of others)
      files = new Map([...files, ...(this.#files.get(other) ?? new Map<string, Uint8Array>())]);
    const names = typeof from === 'string' ? [from] : from;
    const message = o.message ?? `Merge ${names.map((n) => `'${n}'`).join(', ')}`;
    const oid = this.#makeCommit(label, [head, ...others], files, { message });
    this.#advanceHead(oid);
    return this;
  }

  remoteBranch(remote: string, name: string, o: { readonly at?: string } = {}): this {
    const at = o.at === undefined ? this.#headOid() : this.#rev(o.at);
    if (at === undefined) throw new RangeError('scenarioBuilder: remote branch needs a commit');
    this.#remotes.set(`${remote}/${name}`, at);
    return this;
  }

  upstream(name: string, remote: string, remoteBranch: string = name): this {
    this.#upstreams.set(name, `${remote}/${remoteBranch}`);
    return this;
  }

  stash(o: {
    readonly message?: string;
    readonly files: Readonly<Record<string, ScenarioFileContent>>;
  }): this {
    const head = this.#headOid();
    if (head === undefined) throw new RangeError('scenarioBuilder: stash needs a commit on HEAD');
    const base = this.#files.get(head) ?? new Map<string, Uint8Array>();
    const branch = this.#head.kind === 'branch' ? this.#head.name : '(no branch)';
    const subject = this.#commits.find((c) => c.oid === head)?.subject ?? '';
    const indexOid = this.#makeStashCommit(
      [head],
      base,
      `index on ${branch}: ${head.slice(0, 7)} ${subject}`,
    );
    const message =
      o.message === undefined
        ? `WIP on ${branch}: ${head.slice(0, 7)} ${subject}`
        : `On ${branch}: ${o.message}`;
    const files = this.#apply(base, o.files);
    const oid = this.#makeStashCommit([head, indexOid], files, message);
    const shifted = this.#stashes.map((s) => ({ ...s, index: s.index + 1 }));
    this.#stashes.splice(0, this.#stashes.length, ...shifted);
    this.#stashes.unshift({
      index: 0,
      oid,
      baseOid: head,
      indexOid,
      message,
      time: this.#time - dateStep,
    });
    return this;
  }

  #makeStashCommit(parents: readonly Oid[], files: Files, message: string): Oid {
    const trees = buildTrees(
      this.#format,
      new Map([...files].map(([p, content]) => [p, { content }])),
    );
    const tree = trees.get('')?.oid;
    if (tree === undefined) throw new Error('scenarioBuilder: root tree missing');
    const sig = this.#nextSignature(undefined);
    this.#time += dateStep;
    const oid = commitId(this.#format, {
      tree,
      parents,
      author: sig,
      committer: sig,
      message: `${message}\n`,
    });
    this.#stashFiles.set(oid, files);
    return oid;
  }

  index(files: Readonly<Record<string, ScenarioFileContent>>): this {
    this.#index = new Map([...(this.#index ?? []), ...Object.entries(files)]);
    return this;
  }

  worktree(files: Readonly<Record<string, ScenarioFileContent>>): this {
    this.#worktree = new Map([...(this.#worktree ?? []), ...Object.entries(files)]);
    return this;
  }

  statusEntries(entries: readonly StatusEntry[]): this {
    this.#entries = entries.slice();
    return this;
  }

  operation(state: RepositoryOperationState): this {
    this.#operation = state;
    return this;
  }

  config(key: string, value: string, scope: ConfigEntry['scope'] = 'local'): this {
    const origin =
      scope === 'local'
        ? `file:${this.#gitDir()}/config`
        : scope === 'global'
          ? 'file:/home/test/.gitconfig'
          : `${scope}:`;
    this.#config.push({ key, value, scope, origin });
    return this;
  }

  linkedWorktree(
    path: string,
    o: { readonly branch?: string; readonly detachAt?: string; readonly locked?: string } = {},
  ): this {
    const branch = o.branch === undefined ? undefined : unsafeRefName(`refs/heads/${o.branch}`);
    const head = o.branch !== undefined ? this.#rev(o.branch) : this.#rev(o.detachAt ?? 'HEAD');
    this.#linked.push({
      path: unsafeRepoPath(path),
      head,
      ...(branch === undefined ? {} : { branch }),
      isBare: false,
      isDetached: branch === undefined,
      ...(o.locked === undefined ? {} : { locked: o.locked === '' ? {} : { reason: o.locked } }),
      isMain: false,
    });
    return this;
  }

  oid(label: string): Oid {
    const oid = this.#labels.get(label);
    if (oid === undefined)
      throw new RangeError(`scenarioBuilder: unknown label ${JSON.stringify(label)}`);
    return oid;
  }

  #gitDir(): string {
    return this.#bare ? this.#path : `${this.#path.replace(/\/+$/, '')}/.git`;
  }

  build(): ScenarioData {
    const index = new CommitIndex(this.#commits);
    const headOid = this.#headOid();
    const headBranch = this.#head.kind === 'branch' ? this.#head.name : undefined;
    const refs: Ref[] = [];
    for (const [name, oid] of this.#branches) {
      const up = this.#upstreams.get(name);
      const upOid = up === undefined ? undefined : this.#remotes.get(up);
      const linked = this.#linked.find((w) => w.branch === `refs/heads/${name}`);
      refs.push({
        name: unsafeRefName(`refs/heads/${name}`),
        oid,
        objectType: 'commit',
        isHead: name === headBranch,
        ...(up === undefined
          ? {}
          : {
              upstream: unsafeRefName(`refs/remotes/${up}`),
              upstreamRemote: up.slice(0, up.indexOf('/')),
            }),
        ...(up === undefined
          ? {}
          : {
              track:
                upOid === undefined
                  ? { ahead: 0, behind: 0, gone: true }
                  : index.aheadBehind(oid, upOid),
            }),
        ...(linked === undefined ? {} : { worktreePath: linked.path }),
        ...(name === headBranch && !this.#bare ? { worktreePath: this.#path } : {}),
      });
    }
    for (const [name, oid] of this.#remotes) {
      refs.push({
        name: unsafeRefName(`refs/remotes/${name}`),
        oid,
        objectType: 'commit',
        isHead: false,
      });
    }
    for (const [name, t] of this.#tags) {
      refs.push({
        name: unsafeRefName(`refs/tags/${name}`),
        oid: t.oid,
        objectType: t.peeled === undefined ? 'commit' : 'tag',
        ...(t.peeled === undefined ? {} : { peeled: t.peeled }),
        isHead: false,
        ...(t.ref === undefined ? {} : { annotation: t.ref }),
      });
    }
    if (this.#stashes.length > 0 && this.#stashes[0] !== undefined) {
      refs.push({
        name: unsafeRefName('refs/stash'),
        oid: this.#stashes[0].oid,
        objectType: 'commit',
        isHead: false,
      });
    }
    refs.sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));

    const blobs: Record<string, Uint8Array> = {};
    for (const [oid, files] of [...this.#files, ...this.#stashFiles]) {
      for (const [path, content] of files) blobs[blobKey(oid, path)] = content;
    }
    const headFiles =
      headOid === undefined
        ? new Map<string, Uint8Array>()
        : (this.#files.get(headOid) ?? new Map<string, Uint8Array>());
    const indexFiles = this.#index === undefined ? undefined : this.#apply(headFiles, this.#index);
    const worktreeFiles =
      this.#worktree === undefined
        ? undefined
        : this.#apply(indexFiles ?? headFiles, this.#worktree);

    const head: HeadState =
      this.#head.kind === 'detached'
        ? { kind: 'detached', oid: this.#head.oid }
        : headOid === undefined
          ? { kind: 'unborn', ref: unsafeRefName(`refs/heads/${this.#head.name}`) }
          : { kind: 'branch', ref: unsafeRefName(`refs/heads/${this.#head.name}`), oid: headOid };
    const headRef = refs.find((r) => r.isHead);
    const path = unsafeRepoPath(this.#path);
    const gitDir = unsafeRepoPath(this.#gitDir());
    const entries =
      this.#entries ??
      deriveEntries(headFiles, indexFiles ?? headFiles, worktreeFiles ?? indexFiles ?? headFiles);
    const data: ScenarioData = {
      repo: {
        id: unsafeRepoId(this.#id),
        worktree: this.#bare ? null : path,
        gitDir,
        commonDir: gitDir,
        isBare: this.#bare,
        isShallow: false,
        objectFormat: this.#format,
      },
      commits: this.#commits.slice(),
      refs,
      stashes: this.#stashes.map((s) => ({ ...s })),
      status: {
        head,
        ...(headRef?.upstream !== undefined &&
        headRef.track !== undefined &&
        headRef.track.gone !== true
          ? {
              upstream: {
                ref: headRef.upstream,
                ahead: headRef.track.ahead,
                behind: headRef.track.behind,
              },
            }
          : {}),
        entries,
        ...(this.#stashes.length > 0 ? { stashCount: this.#stashes.length } : {}),
        operation: this.#operation,
        untrackedMode: 'normal',
        truncated: false,
      },
      blobs,
      config: this.#config.slice(),
      worktrees: [
        {
          path,
          ...(headOid === undefined ? {} : { head: headOid }),
          ...(head.kind === 'branch' || head.kind === 'unborn'
            ? { branch: head.ref ?? unsafeRefName('refs/heads/main') }
            : {}),
          isBare: this.#bare,
          isDetached: head.kind === 'detached',
          isMain: true,
        },
        ...this.#linked,
      ],
      ...(indexFiles === undefined ? {} : { index: Object.fromEntries(indexFiles) }),
      ...(worktreeFiles === undefined ? {} : { worktreeFiles: Object.fromEntries(worktreeFiles) }),
    };
    return data;
  }
}

const noModes = { head: '000000', index: '000000', worktree: '000000' } as const;

function sameBytes(a: Uint8Array | undefined, b: Uint8Array | undefined): boolean {
  if (a === undefined || b === undefined) return a === b;
  return a.length === b.length && a.every((x, i) => x === b[i]);
}

/** Porcelain-v2-like status entries from HEAD, index and worktree file sets. */
function deriveEntries(head: Files, index: Files, worktree: Files): StatusEntry[] {
  const out: StatusEntry[] = [];
  const paths = [...new Set([...head.keys(), ...index.keys(), ...worktree.keys()])].sort();
  for (const p of paths) {
    const h = head.get(p);
    const i = index.get(p);
    const w = worktree.get(p);
    // Keys are repository-relative paths by the ScenarioData contract.
    const path = p as StatusEntry['path'];
    if (h === undefined && i === undefined) {
      out.push({ path, index: '?', worktree: '?', modes: noModes, pathLossy: false });
      continue;
    }
    const x = h === undefined ? 'A' : i === undefined ? 'D' : sameBytes(h, i) ? '.' : 'M';
    const y = i === undefined ? '.' : w === undefined ? 'D' : sameBytes(i, w) ? '.' : 'M';
    if (x === '.' && y === '.') continue;
    const mode = (b: Uint8Array | undefined): string => (b === undefined ? '000000' : '100644');
    out.push({
      path,
      index: x,
      worktree: y,
      modes: { head: mode(h), index: mode(i), worktree: mode(w) },
      pathLossy: false,
    });
  }
  return out;
}

/** Starts a scenario: an empty repository whose HEAD is the unborn `main` branch. */
export function scenarioBuilder(opts: ScenarioBuilderOptions = {}): ScenarioBuilder {
  return new Builder(opts);
}

function isMap(
  x: Readonly<Record<string, ScenarioFileContent>> | ReadonlyMap<string, ScenarioFileContent>,
): x is ReadonlyMap<string, ScenarioFileContent> {
  return x instanceof Map;
}
