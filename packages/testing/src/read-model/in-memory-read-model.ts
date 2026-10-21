/** {@link ReadEngine} served from a {@link ScenarioData} object (ADR-0003: narrow fakes). */
import {
  oidToBytes,
  refKind,
  sniffBinary,
  sniffMime,
  type Blob,
  type BlobInfo,
  type Commit,
  type CommitSummary,
  type ConfigEntry,
  type Diff,
  type DiffOptions,
  type FileDiff,
  type FileDiffSummary,
  type FileHistoryEntry,
  type HeadState,
  type Oid,
  type Ref,
  type RefName,
  type RepoRelativePath,
  type RepositoryInfo,
  type RepositoryOperationState,
  type Revspec,
  type StashRef,
  type StatusCode,
  type TreeEntry,
  type WorkingTreeStatus,
} from '@git-averse/domain';
import {
  assertNever,
  createResultStream,
  ok,
  type AppError,
  type AsyncResult,
  type CallOptions,
  type Result,
  type ResultStream,
  type StreamSummary,
} from '@git-averse/kernel';
import type {
  BlobPort,
  ColumnarBatch,
  CommitLogPort,
  CommitQuery,
  ConfigPort,
  ConfigScope,
  ContainingRefKind,
  DiffPort,
  DiffSpec,
  FileHistoryPort,
  GitCapabilities,
  GraphQuery,
  GraphSourcePort,
  ReadEngine,
  RefEnrichField,
  RefListOptions,
  RefsPort,
  RepositoryDiscoveryPort,
  StatusOptions,
  StatusPort,
} from '@git-averse/ports';

import { bytesEqual, decodeLossy } from '../internal/bytes.js';
import { abortedErr, fakeErr, toAppError, type ErrorLike } from '../internal/errors.js';

import { CommitIndex } from './commit-index.js';
import {
  compareSides,
  fileDiffOf,
  type FileChange,
  type Side,
  type SideFile,
} from './diff-model.js';
import { blobId, buildTrees } from './git-objects.js';
import { pathspecMatcher } from './pathspec.js';
import { refTargetOid, resolveRevision, type RevisionContext } from './revisions.js';
import { scenarioPath, type ScenarioData } from './scenario-data.js';

/** `port.method` names of the read engine, for `failNext` and call counting. */
export type ReadModelMethod =
  | `discovery.${keyof RepositoryDiscoveryPort}`
  | `graph.${keyof GraphSourcePort}`
  | `log.${keyof CommitLogPort}`
  | `refs.${keyof RefsPort}`
  | `status.${keyof StatusPort}`
  | `diff.${keyof DiffPort}`
  | `blob.${keyof BlobPort}`
  | `history.${keyof FileHistoryPort}`
  | `config.${keyof ConfigPort}`;

/** Options of {@link InMemoryReadModel}. */
export interface InMemoryReadModelOptions {
  /** Commits per `ColumnarBatch` of `graph.stream` (default 256). */
  readonly batchSize?: number;
}

/** Capabilities of git 2.43 on Linux, the default of the fake. */
export const defaultCapabilities: GitCapabilities = Object.freeze({
  version: Object.freeze({ major: 2, minor: 43, patch: 0, raw: '2.43.0' }),
  aheadBehindFormat: true,
  reftable: false,
  fsmonitorBuiltin: false,
  sparseCone: true,
  executable: '/usr/bin/git',
});

interface Derived {
  readonly index: CommitIndex;
  readonly head: Oid | undefined;
  readonly trees: Map<string, Map<string, SideFile>>;
}

const statusToDiff: Partial<Record<StatusCode, FileDiffSummary['status']>> = {
  M: 'M',
  A: 'A',
  D: 'D',
  R: 'R',
  C: 'C',
  T: 'T',
  U: 'U',
};

const internalRefPrefix = 'refs/git-averse/';

function cloneData(d: ScenarioData): ScenarioData {
  return structuredClone(d);
}

function toSummary(c: Commit): CommitSummary {
  return { oid: c.oid, parents: c.parents, author: c.author, subject: c.subject };
}

function compileText(text: string, regex: boolean): Result<(s: string) => boolean> {
  if (!regex) return ok((s) => s.includes(text));
  try {
    const re = new RegExp(text);
    return ok((s) => re.test(s));
  } catch (e: unknown) {
    if (!(e instanceof SyntaxError)) throw e;
    return fakeErr('InvalidArgument', 'readModel.regex', 'Invalid regular expression.', {
      pattern: text,
    });
  }
}

/** git `--author` patterns are regular expressions; an invalid one is matched literally. */
function authorMatcher(patterns: readonly string[] | undefined): (who: string) => boolean {
  if (patterns === undefined || patterns.length === 0) return () => true;
  const tests = patterns.map((p) => {
    try {
      const re = new RegExp(p);
      return (s: string) => re.test(s);
    } catch (e: unknown) {
      if (!(e instanceof SyntaxError)) throw e;
      return (s: string) => s.includes(p);
    }
  });
  return (who) => tests.some((t) => t(who));
}

function hasControl(s: string): boolean {
  for (let i = 0; i < s.length; i++) {
    const c = s.charCodeAt(i);
    if (c < 0x20 || c === 0x7f) return true;
  }
  return false;
}

function validConfigKey(key: string): boolean {
  if (key.startsWith('-') || hasControl(key)) return false;
  const first = key.indexOf('.');
  const last = key.lastIndexOf('.');
  if (first <= 0 || last === key.length - 1) return false;
  return (
    /^[A-Za-z0-9-]+$/.test(key.slice(0, first)) &&
    /^[A-Za-z][A-Za-z0-9-]*$/.test(key.slice(last + 1))
  );
}

/** Compares config keys: section and name case-insensitively, subsection exactly. */
function sameConfigKey(a: string, b: string): boolean {
  const norm = (k: string): string => {
    const first = k.indexOf('.');
    const last = k.lastIndexOf('.');
    if (first < 0) return k.toLowerCase();
    return `${k.slice(0, first).toLowerCase()}${k.slice(first, last)}${k.slice(last).toLowerCase()}`;
  };
  return norm(a) === norm(b);
}

function refPatternMatcher(patterns: readonly string[]): (name: string) => boolean {
  const tests = patterns.map((p) => {
    if (/[*?[]/.test(p)) {
      const re = new RegExp(
        `^${p
          .replace(/[.+^${}()|\\]/g, '\\$&')
          .replace(/\*/g, '.*')
          .replace(/\?/g, '.')}$`,
      );
      return (n: string) => re.test(n);
    }
    // for-each-ref: a plain pattern matches the ref itself or a prefix ending at a '/'.
    const prefix = p.endsWith('/') ? p : `${p}/`;
    return (n: string) => n === p || n.startsWith(prefix);
  });
  return (name) => tests.some((t) => t(name));
}

/**
 * Serves every read port from plain data. Writes (`config.set`/`unset`) change the data;
 * `discovery.init` is `Unsupported`. Behaviour is git's where the data allows it, with these
 * simplifications: renames are exact-content only; `graph.stream` and `log.search` with paths
 * keep real parents (no history simplification); `diff` of a merge with `parent: 'all'` lists
 * files that differ from every parent, with hunks against the first parent; when `index` or
 * `worktreeFiles` are absent, worktree/index diffs are derived from `status.entries` (no hunks).
 *
 * Every method returns `Err(Cancelled)` for an aborted signal, `Err(NotARepository)` for a
 * `RepositoryInfo` with a different `id`, and the error queued by {@link failNext}.
 */
export class InMemoryReadModel implements ReadEngine {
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

  #data: ScenarioData;
  #derived: Derived | undefined;
  readonly #batchSize: number;
  readonly #calls: ReadModelMethod[] = [];
  readonly #failures = new Map<ReadModelMethod, AppError[]>();

  constructor(
    data: ScenarioData,
    caps?: Partial<GitCapabilities>,
    opts: InMemoryReadModelOptions = {},
  ) {
    this.#data = cloneData(data);
    this.capabilities = { ...defaultCapabilities, ...caps };
    this.#batchSize = Math.max(1, opts.batchSize ?? 256);
    this.discovery = this.#discoveryPort();
    this.graph = { stream: (repo, q, o) => this.#graphStream(repo, q, o) };
    this.log = this.#logPort();
    this.refs = this.#refsPort();
    this.status = {
      status: (repo, opts2, o) => this.#run('status.status', repo, o, () => this.#status(opts2)),
    };
    this.diff = this.#diffPort();
    this.blob = this.#blobPort();
    this.history = { history: (repo, path, opts2, o) => this.#history(repo, path, opts2, o) };
    this.config = this.#configPort();
  }

  /** A copy of the current scenario. */
  get data(): ScenarioData {
    return cloneData(this.#data);
  }

  /** Every port call in order (`port.method`). */
  get calls(): readonly ReadModelMethod[] {
    return this.#calls;
  }

  /** Number of calls of `method` (of every method when absent). */
  callCount(method?: ReadModelMethod): number {
    return method === undefined
      ? this.#calls.length
      : this.#calls.filter((c) => c === method).length;
  }

  /** Changes the scenario in place (e.g. a new commit, a moved ref); later calls see it. */
  mutate(fn: (d: ScenarioData) => void): void {
    fn(this.#data);
    this.#derived = undefined;
  }

  /** Makes the next call of `method` fail with `error` (queued per method). */
  failNext(method: ReadModelMethod, error: ErrorLike): void {
    const list = this.#failures.get(method) ?? [];
    list.push(toAppError(error, `readModel.${method}`));
    this.#failures.set(method, list);
  }

  // --- infrastructure -----------------------------------------------------------------------

  #begin(
    method: ReadModelMethod,
    repo: RepositoryInfo | null,
    o: CallOptions | undefined,
  ): Result<undefined> {
    this.#calls.push(method);
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const injected = this.#failures.get(method)?.shift();
    if (injected !== undefined) return { ok: false, error: injected };
    if (repo !== null && repo.id !== this.#data.repo.id) {
      return fakeErr(
        'NotARepository',
        'readModel.otherRepo',
        'Not the repository of this scenario.',
        {
          repoId: repo.id,
        },
      );
    }
    return ok(undefined);
  }

  async #run<T>(
    method: ReadModelMethod,
    repo: RepositoryInfo | null,
    o: CallOptions | undefined,
    body: () => Result<T>,
  ): AsyncResult<T> {
    const pre = this.#begin(method, repo, o);
    if (!pre.ok) return pre;
    return body();
  }

  #stream<T>(
    method: ReadModelMethod,
    repo: RepositoryInfo,
    o: CallOptions | undefined,
    produce: () => Result<readonly T[]>,
  ): ResultStream<T> {
    return createResultStream<T>(
      async (push, signal): Promise<Result<StreamSummary>> => {
        const pre = this.#begin(method, repo, o);
        if (!pre.ok) return pre;
        const items = produce();
        if (!items.ok) return items;
        let count = 0;
        for (const item of items.value) {
          if (signal.aborted) break;
          await push(item);
          count++;
        }
        return ok({ count, partial: false });
      },
      o?.signal === undefined ? {} : { signal: o.signal },
    );
  }

  #d(): Derived {
    if (this.#derived !== undefined) return this.#derived;
    const index = new CommitIndex(this.#data.commits);
    const trees = new Map<string, Map<string, SideFile>>();
    const modes = this.#data.modes ?? {};
    for (const [key, content] of Object.entries(this.#data.blobs)) {
      const colon = key.indexOf(':');
      if (colon < 0) continue;
      const oid = key.slice(0, colon);
      const path = key.slice(colon + 1);
      let files = trees.get(oid);
      if (files === undefined) {
        files = new Map();
        trees.set(oid, files);
      }
      files.set(path, { content, mode: modes[key] ?? '100644' });
    }
    const head = this.#headOid(index);
    this.#derived = { index, head, trees };
    return this.#derived;
  }

  #headOid(index: CommitIndex): Oid | undefined {
    const h = this.#data.status.head;
    if (h.oid !== undefined) return h.oid;
    if (h.kind === 'branch' && h.ref !== undefined) {
      const r = this.#data.refs.find((x) => x.name === h.ref);
      if (r !== undefined && index.has(refTargetOid(r))) return refTargetOid(r);
    }
    return undefined;
  }

  #revCtx(): RevisionContext {
    const d = this.#d();
    return { index: d.index, refs: this.#data.refs, stashes: this.#data.stashes, head: d.head };
  }

  #resolve(rev: string): Result<Oid> {
    return resolveRevision(this.#revCtx(), rev);
  }

  #filesOf(oid: Oid): Side {
    return this.#d().trees.get(oid) ?? new Map<string, SideFile>();
  }

  #sideFromRecord(rec: Record<string, Uint8Array>, prefix: string): Side {
    const modes = this.#data.modes ?? {};
    const m = new Map<string, SideFile>();
    for (const [path, content] of Object.entries(rec)) {
      m.set(path, { content, mode: modes[`${prefix}${path}`] ?? modes[path] ?? '100644' });
    }
    return m;
  }

  #headSide(): Side {
    const h = this.#d().head;
    return h === undefined ? new Map() : this.#filesOf(h);
  }

  #indexSide(): Side {
    return this.#data.index === undefined
      ? this.#headSide()
      : this.#sideFromRecord(this.#data.index, ':');
  }

  #worktreeSide(): Side {
    return this.#data.worktreeFiles === undefined
      ? this.#indexSide()
      : this.#sideFromRecord(this.#data.worktreeFiles, 'worktree:');
  }

  // --- discovery ----------------------------------------------------------------------------

  #discoveryPort(): RepositoryDiscoveryPort {
    return {
      discover: (path, o) =>
        this.#run('discovery.discover', null, o, () => {
          const repo = this.#data.repo;
          const trim = (p: string): string => p.replace(/[\\/]+$/, '');
          const p = trim(path);
          const roots = [repo.worktree, repo.gitDir, repo.commonDir]
            .filter((x): x is NonNullable<typeof x> => x !== null)
            .map(trim);
          const inside = roots.some(
            (r) => p === r || p.startsWith(`${r}/`) || p.startsWith(`${r}\\`),
          );
          return inside
            ? ok(repo)
            : fakeErr('NotARepository', 'readModel.notARepository', 'Not a git repository.', {
                path,
              });
        }),
      head: (repo, o) =>
        this.#run('discovery.head', repo, o, (): Result<HeadState> => ok(this.#data.status.head)),
      operationState: (repo, o) =>
        this.#run('discovery.operationState', repo, o, (): Result<RepositoryOperationState> =>
          ok(this.#data.status.operation),
        ),
      init: (_path, _opts, o) =>
        this.#run('discovery.init', null, o, (): Result<RepositoryInfo> =>
          fakeErr('Unsupported', 'readModel.init', 'InMemoryReadModel cannot create repositories.'),
        ),
    };
  }

  // --- log ----------------------------------------------------------------------------------

  #logPort(): CommitLogPort {
    return {
      commit: (repo, oid, o) => this.#run('log.commit', repo, o, () => this.#commit(oid)),
      commits: (repo, oids, o) =>
        this.#run('log.commits', repo, o, () => {
          const out: Commit[] = [];
          for (const oid of oids) {
            const c = this.#commit(oid);
            if (!c.ok) return c;
            out.push(c.value);
          }
          return ok(out);
        }),
      search: (repo, q, o) => this.#stream('log.search', repo, o, () => this.#search(q)),
      revParse: (repo, rev, o) => this.#run('log.revParse', repo, o, () => this.#resolve(rev)),
      mergeBase: (repo, a, b, o) =>
        this.#run('log.mergeBase', repo, o, () => {
          const x = this.#resolve(a);
          if (!x.ok) return x;
          const y = this.#resolve(b);
          if (!y.ok) return y;
          return ok(this.#d().index.mergeBase(x.value, y.value));
        }),
      isAncestor: (repo, a, b, o) =>
        this.#run('log.isAncestor', repo, o, () => {
          const x = this.#resolve(a);
          if (!x.ok) return x;
          const y = this.#resolve(b);
          if (!y.ok) return y;
          return ok(this.#d().index.isAncestor(x.value, y.value));
        }),
      containingRefs: (repo, oid, kind, o) =>
        this.#run('log.containingRefs', repo, o, () => this.#containing(oid, kind)),
    };
  }

  #commit(oid: Oid): Result<Commit> {
    const c = this.#d().index.get(oid);
    return c === undefined
      ? fakeErr('NotFound', 'readModel.commit', 'No such commit.', { oid })
      : ok(c);
  }

  #containing(oid: Oid, kind: ContainingRefKind): Result<readonly RefName[]> {
    const index = this.#d().index;
    const wanted = kind === 'branch' ? 'branch' : kind === 'remote' ? 'remoteBranch' : 'tag';
    const names = this.#data.refs
      .filter((r) => refKind(r.name) === wanted && index.has(refTargetOid(r)))
      .filter((r) => index.isAncestor(oid, refTargetOid(r)))
      .map((r) => r.name)
      .sort();
    return ok(names);
  }

  #tipsOf(refs: CommitQuery['refs']): Result<readonly Oid[]> {
    const d = this.#d();
    if (refs === 'all') {
      const tips = this.#data.refs.map(refTargetOid).filter((o) => d.index.has(o));
      if (d.head !== undefined) tips.unshift(d.head);
      return ok(tips);
    }
    if (refs === undefined || refs.length === 0) return ok(d.head === undefined ? [] : [d.head]);
    const out: Oid[] = [];
    for (const r of refs) {
      const x = this.#resolve(r);
      if (!x.ok) return x;
      out.push(x.value);
    }
    return ok(out);
  }

  /**
   * True when `oid` changes a path selected by `select`: relative to its parent, or for a merge
   * relative to every parent (git shows a merge only when it is not TREESAME to any parent).
   */
  #touches(oid: Oid, select: (p: string) => boolean): boolean {
    const hit = (changes: readonly FileChange[]): boolean =>
      changes.some(
        (c) =>
          select(c.summary.path) ||
          (c.summary.origPath !== undefined && select(c.summary.origPath)),
      );
    const parents = this.#d().index.get(oid)?.parents ?? [];
    if (parents.length <= 1) return hit(this.#changesVsFirstParent(oid, {}));
    const mine = this.#filesOf(oid);
    return parents.every((p) => hit(compareSides(this.#filesOf(p), mine, {})));
  }

  #changesVsFirstParent(oid: Oid, opts: DiffOptions): readonly FileChange[] {
    const parent = this.#d().index.get(oid)?.parents[0];
    const old = parent === undefined ? new Map<string, SideFile>() : this.#filesOf(parent);
    return compareSides(old, this.#filesOf(oid), opts);
  }

  #search(q: CommitQuery): Result<readonly CommitSummary[]> {
    const tips = this.#tipsOf(q.refs);
    if (!tips.ok) return tips;
    const d = this.#d();
    const text = q.text === undefined ? undefined : compileText(q.text, q.grepRegex === true);
    if (text !== undefined && !text.ok) return text;
    const pick =
      q.pickaxe === undefined ? undefined : compileText(q.pickaxe.text, q.pickaxe.regex === true);
    if (pick !== undefined && !pick.ok) return pick;
    const fields = q.textIn ?? ['message'];
    const author = authorMatcher(q.authors);
    const select =
      q.paths === undefined || q.paths.length === 0 ? undefined : pathspecMatcher(q.paths);
    const prefix = q.shaPrefix?.toLowerCase();
    const out: CommitSummary[] = [];
    let skipped = 0;
    for (const oid of d.index.walk(tips.value, [], 'date')) {
      const c = d.index.get(oid);
      if (c === undefined) continue;
      if (prefix !== undefined && !c.oid.startsWith(prefix)) continue;
      if (q.since !== undefined && c.committer.time < q.since) continue;
      if (q.until !== undefined && c.committer.time > q.until) continue;
      if (!author(`${c.author.name} <${c.author.email}>`)) continue;
      if (text !== undefined) {
        const haystacks = fields.map((f) =>
          f === 'message'
            ? c.body === ''
              ? c.subject
              : `${c.subject}\n\n${c.body}`
            : f === 'author'
              ? `${c.author.name} <${c.author.email}>`
              : `${c.committer.name} <${c.committer.email}>`,
        );
        if (!haystacks.some((h) => text.value(h))) continue;
      }
      if (select !== undefined && !this.#touches(oid, select)) continue;
      if (
        pick !== undefined &&
        !this.#pickaxeHit(oid, q.pickaxe?.regex === true, pick.value, q.pickaxe?.text ?? '')
      )
        continue;
      if (q.skip !== undefined && skipped < q.skip) {
        skipped++;
        continue;
      }
      out.push(toSummary(c));
      if (q.limit !== undefined && out.length >= q.limit) break;
    }
    return ok(out);
  }

  /** `-S`: the number of occurrences changes; `-G`: an added or removed line matches. */
  #pickaxeHit(oid: Oid, regex: boolean, test: (s: string) => boolean, text: string): boolean {
    for (const change of this.#changesVsFirstParent(oid, {})) {
      const before = change.old === undefined ? '' : decodeLossy(change.old.content);
      const after = change.new === undefined ? '' : decodeLossy(change.new.content);
      if (regex) {
        const diff = fileDiffOf(change, { context: 0 });
        if (diff.hunks.some((h) => h.lines.some((l) => l.kind !== 'context' && test(l.text))))
          return true;
      } else if (text !== '' && before.split(text).length !== after.split(text).length) {
        return true;
      }
    }
    return false;
  }

  // --- graph --------------------------------------------------------------------------------

  #graphStream(
    repo: RepositoryInfo,
    q: GraphQuery,
    o: CallOptions | undefined,
  ): ResultStream<ColumnarBatch> {
    return createResultStream<ColumnarBatch>(
      async (push, signal): Promise<Result<StreamSummary>> => {
        const pre = this.#begin('graph.stream', repo, o);
        if (!pre.ok) return pre;
        const include: Oid[] = [];
        const exclude: Oid[] = [];
        for (const r of q.include) {
          const x = this.#resolve(r);
          if (!x.ok) return x;
          include.push(x.value);
        }
        for (const r of q.exclude) {
          const x = this.#resolve(r);
          if (!x.ok) return x;
          exclude.push(x.value);
        }
        const d = this.#d();
        const author = authorMatcher(q.authors);
        const select =
          q.paths === undefined || q.paths.length === 0 ? undefined : pathspecMatcher(q.paths);
        const commits: Commit[] = [];
        let skipped = 0;
        for (const oid of d.index.walk(include, exclude, q.order, q.firstParent === true)) {
          const c = d.index.get(oid);
          if (c === undefined) continue;
          if (q.since !== undefined && c.committer.time < q.since) continue;
          if (q.until !== undefined && c.committer.time > q.until) continue;
          if (!author(`${c.author.name} <${c.author.email}>`)) continue;
          if (select !== undefined && !this.#touches(oid, select)) continue;
          if (q.skip !== undefined && skipped < q.skip) {
            skipped++;
            continue;
          }
          commits.push(c);
          if (q.limit !== undefined && commits.length >= q.limit) break;
        }
        let count = 0;
        for (let i = 0; i < commits.length; i += this.#batchSize) {
          if (signal.aborted) break;
          const batch = this.#columnar(
            commits.slice(i, i + this.#batchSize),
            q.firstParent === true,
          );
          await push(batch);
          count += batch.count;
        }
        return ok({ count, partial: false });
      },
      o?.signal === undefined ? {} : { signal: o.signal },
    );
  }

  #columnar(commits: readonly Commit[], firstParent: boolean): ColumnarBatch {
    const oidLen = this.#data.repo.objectFormat === 'sha256' ? 32 : 20;
    const parentsOf = (c: Commit): readonly Oid[] =>
      firstParent ? c.parents.slice(0, 1) : c.parents;
    const totalParents = commits.reduce((n, c) => n + parentsOf(c).length, 0);
    const oids = new Uint8Array(commits.length * oidLen);
    const parentOffsets = new Uint32Array(commits.length + 1);
    const parentOids = new Uint8Array(totalParents * oidLen);
    const authorTimes = new Float64Array(commits.length);
    const isMerge = new Uint8Array(commits.length);
    let p = 0;
    commits.forEach((c, i) => {
      oids.set(oidToBytes(c.oid), i * oidLen);
      parentOffsets[i] = p;
      for (const parent of parentsOf(c)) {
        parentOids.set(oidToBytes(parent), p * oidLen);
        p++;
      }
      authorTimes[i] = c.author.time;
      isMerge[i] = c.parents.length > 1 ? 1 : 0;
    });
    parentOffsets[commits.length] = p;
    return {
      count: commits.length,
      oidLen,
      oids,
      parentOffsets,
      parentOids,
      authorTimes,
      authorNames: commits.map((c) => c.author.name),
      authorEmails: commits.map((c) => c.author.email),
      subjects: commits.map((c) => c.subject),
      isMerge,
    };
  }

  // --- refs ---------------------------------------------------------------------------------

  #refsPort(): RefsPort {
    return {
      list: (repo, opts, o) => this.#run('refs.list', repo, o, () => this.#listRefs(opts)),
      enrich: (repo, names, fields, o) =>
        this.#run('refs.enrich', repo, o, () => ok(this.#enrich(names, fields))),
      stashes: (repo, o) =>
        this.#run('refs.stashes', repo, o, (): Result<readonly StashRef[]> =>
          ok(this.#data.stashes.slice().sort((a, b) => a.index - b.index)),
        ),
    };
  }

  #listRefs(opts: RefListOptions | undefined): Result<readonly Ref[]> {
    const patterns = opts?.patterns ?? [];
    const bad = patterns.find((p) => p.startsWith('-') || hasControl(p));
    if (bad !== undefined) {
      return fakeErr('InvalidArgument', 'readModel.refPattern', 'Invalid ref pattern.', {
        pattern: bad,
      });
    }
    const match = patterns.length === 0 ? () => true : refPatternMatcher(patterns);
    const refs = this.#data.refs
      .filter((r) => !r.name.startsWith(internalRefPrefix) && match(r.name))
      .map((r) => {
        // The cheap pass never carries the fields `enrich` loads.
        return cheapRef(r);
      })
      .sort((a, b) => (a.name < b.name ? -1 : a.name > b.name ? 1 : 0));
    return ok(refs);
  }

  #enrich(names: readonly RefName[], fields: readonly RefEnrichField[]): readonly Ref[] {
    const d = this.#d();
    const out: Ref[] = [];
    for (const name of names) {
      const r = this.#data.refs.find((x) => x.name === name);
      if (r === undefined || name.startsWith(internalRefPrefix)) continue;
      const annotation = r.annotation;
      let ref: Ref = cheapRef(r);
      if (fields.includes('annotation') && annotation !== undefined) ref = { ...ref, annotation };
      const target = refTargetOid(r);
      if (fields.includes('aheadBehindHead') && d.head !== undefined && d.index.has(target)) {
        ref = { ...ref, aheadBehindHead: d.index.aheadBehind(target, d.head) };
      }
      out.push(ref);
    }
    return out;
  }

  // --- status -------------------------------------------------------------------------------

  #status(opts: StatusOptions): Result<WorkingTreeStatus> {
    if (this.#data.repo.isBare) {
      return fakeErr(
        'Unsupported',
        'readModel.bareStatus',
        'A bare repository has no working tree.',
      );
    }
    const select = pathspecMatcher(opts.paths);
    const s = this.#data.status;
    const entries = s.entries.filter((e) => {
      if (e.index === '?' && opts.untracked === 'no') return false;
      if (e.index === '!' && opts.ignored !== true) return false;
      return select(e.path);
    });
    return ok({ ...s, entries, untrackedMode: opts.untracked });
  }

  // --- diff ---------------------------------------------------------------------------------

  #diffPort(): DiffPort {
    return {
      summary: (repo, spec, opts, o) =>
        this.#run('diff.summary', repo, o, () => {
          const r = this.#changes(spec, opts);
          return r.ok ? ok({ files: r.value.map((c) => c.summary), truncated: false }) : r;
        }),
      file: (repo, spec, path, opts, o) =>
        this.#run('diff.file', repo, o, () => {
          const r = this.#changes(spec, opts);
          if (!r.ok) return r;
          const change = r.value.find((c) => c.summary.path === path);
          return change === undefined
            ? fakeErr('NotFound', 'readModel.diffPath', 'The path is not part of this diff.', {
                path,
              })
            : ok(fileDiffOf(change, opts));
        }),
      patch: (repo, spec, paths, opts, o) =>
        this.#stream('diff.patch', repo, o, (): Result<readonly FileDiff[]> => {
          const r = this.#changes(spec, opts);
          if (!r.ok) return r;
          const wanted = new Set<string>(paths);
          return ok(
            r.value
              .filter((c) => wanted.size === 0 || wanted.has(c.summary.path))
              .map((c) => fileDiffOf(c, opts)),
          );
        }),
      combinedSummary: (repo, oids, opts, o) =>
        this.#run('diff.combinedSummary', repo, o, (): Result<Diff> => {
          const byPath = new Map<string, FileDiffSummary>();
          for (const oid of oids) {
            if (!this.#d().index.has(oid)) return this.#unknownCommit(oid);
            for (const c of this.#changesVsFirstParent(oid, opts)) {
              if (!byPath.has(c.summary.path)) byPath.set(c.summary.path, c.summary);
            }
          }
          const files = [...byPath.values()].sort((a, b) =>
            a.path < b.path ? -1 : a.path > b.path ? 1 : 0,
          );
          return ok({ files, truncated: false });
        }),
    };
  }

  #unknownCommit(oid: string): Result<never> {
    return fakeErr('UnknownRevision', 'readModel.unknownCommit', 'Unknown commit.', {
      revision: oid,
    });
  }

  #fromStatus(column: 'index' | 'worktree' | 'either'): readonly FileChange[] {
    const out: FileChange[] = [];
    for (const e of this.#data.status.entries) {
      const code =
        column === 'index'
          ? e.index
          : column === 'worktree'
            ? e.worktree
            : e.worktree !== '.'
              ? e.worktree
              : e.index;
      const status = statusToDiff[code];
      if (status === undefined) continue;
      out.push({
        summary: {
          path: e.path,
          ...(e.origPath === undefined ? {} : { origPath: e.origPath }),
          status,
          binary: false,
        },
        old: undefined,
        new: undefined,
      });
    }
    return out.sort((a, b) => (a.summary.path < b.summary.path ? -1 : 1));
  }

  #changes(spec: DiffSpec, opts: DiffOptions): Result<readonly FileChange[]> {
    const index = this.#d().index;
    const hasIndex = this.#data.index !== undefined;
    const hasWorktree = this.#data.worktreeFiles !== undefined;
    switch (spec.kind) {
      case 'worktree':
        return ok(
          hasWorktree
            ? compareSides(this.#indexSide(), this.#worktreeSide(), opts)
            : this.#fromStatus('worktree'),
        );
      case 'index':
        return ok(
          hasIndex
            ? compareSides(this.#headSide(), this.#indexSide(), opts)
            : this.#fromStatus('index'),
        );
      case 'head':
        return ok(
          hasWorktree || hasIndex
            ? compareSides(this.#headSide(), this.#worktreeSide(), opts)
            : this.#fromStatus('either'),
        );
      case 'commit': {
        const c = index.get(spec.oid);
        if (c === undefined) return this.#unknownCommit(spec.oid);
        const parent = spec.parent;
        if (parent === 'all' && c.parents.length > 1) {
          const perParent = c.parents.map((p) =>
            compareSides(this.#filesOf(p), this.#filesOf(c.oid), opts),
          );
          const first = perParent[0] ?? [];
          return ok(
            first.filter((ch) =>
              perParent.every((list) => list.some((x) => x.summary.path === ch.summary.path)),
            ),
          );
        }
        const base =
          parent === undefined || parent === 'first' || parent === 'all' ? c.parents[0] : parent;
        if (
          base !== undefined &&
          parent !== undefined &&
          parent !== 'first' &&
          parent !== 'all' &&
          !c.parents.includes(base)
        ) {
          return fakeErr('InvalidArgument', 'readModel.notAParent', 'Not a parent of the commit.', {
            parent: base,
          });
        }
        return ok(
          compareSides(
            base === undefined ? new Map() : this.#filesOf(base),
            this.#filesOf(c.oid),
            opts,
          ),
        );
      }
      case 'range': {
        const from = this.#resolve(spec.from);
        if (!from.ok) return from;
        const to = this.#resolve(spec.to);
        if (!to.ok) return to;
        return ok(compareSides(this.#filesOf(from.value), this.#filesOf(to.value), opts));
      }
      case 'stash': {
        const s = this.#data.stashes.find((x) => x.index === spec.index);
        if (s === undefined) return this.#unknownCommit(`stash@{${String(spec.index)}}`);
        return ok(compareSides(this.#filesOf(s.baseOid), this.#filesOf(s.oid), opts));
      }
      case 'commitVsWorktree': {
        if (!index.has(spec.oid)) return this.#unknownCommit(spec.oid);
        return ok(compareSides(this.#filesOf(spec.oid), this.#worktreeSide(), opts));
      }
      default:
        return assertNever(spec);
    }
  }

  // --- blob ---------------------------------------------------------------------------------

  #blobPort(): BlobPort {
    return {
      read: (repo, rev, path, opts, o) =>
        this.#run('blob.read', repo, o, (): Result<Blob> => {
          const f = this.#fileAt(rev, path);
          if (!f.ok) return f;
          const bytes = f.value.content;
          const max = opts.maxBytes;
          const truncated = max !== undefined && bytes.length > max;
          return ok({
            oid: blobId(this.#data.repo.objectFormat, bytes),
            size: bytes.length,
            bytes: truncated ? bytes.slice(0, max) : bytes.slice(),
            truncated,
            info: this.#info(bytes, path),
          });
        }),
      info: (repo, rev, path, o) =>
        this.#run('blob.info', repo, o, (): Result<BlobInfo> => {
          const f = this.#fileAt(rev, path);
          return f.ok ? ok(this.#info(f.value.content, path)) : f;
        }),
      lsTree: (repo, rev, path, o) =>
        this.#run('blob.lsTree', repo, o, () => this.#lsTree(rev, path)),
    };
  }

  #info(bytes: Uint8Array, path: string): BlobInfo {
    const mime = sniffMime(bytes, path);
    return {
      isBinary: sniffBinary(bytes),
      size: bytes.length,
      ...(mime === undefined ? {} : { mime }),
    };
  }

  #fileAt(rev: Revspec, path: RepoRelativePath): Result<SideFile> {
    const oid = this.#resolve(rev);
    if (!oid.ok) return oid;
    const f = this.#filesOf(oid.value).get(path);
    return f === undefined
      ? fakeErr('NotFound', 'readModel.blobPath', 'The path does not exist at this revision.', {
          path,
        })
      : ok(f);
  }

  #lsTree(rev: Revspec, path: RepoRelativePath | undefined): Result<readonly TreeEntry[]> {
    const oid = this.#resolve(rev);
    if (!oid.ok) return oid;
    const files = this.#filesOf(oid.value);
    const trees = buildTrees(this.#data.repo.objectFormat, files);
    const dir = path ?? '';
    const tree = trees.get(dir);
    if (tree === undefined) {
      return fakeErr('NotFound', 'readModel.treePath', 'No such directory at this revision.', {
        path: dir,
      });
    }
    return ok(
      tree.entries.map((e): TreeEntry => {
        const full = dir === '' ? e.name : `${dir}/${e.name}`;
        const rel = scenarioPath(full);
        if (e.mode === '40000') return { path: rel, mode: '040000', type: 'tree', oid: e.oid };
        if (e.mode === '160000') return { path: rel, mode: e.mode, type: 'commit', oid: e.oid };
        return {
          path: rel,
          mode: e.mode,
          type: 'blob',
          oid: e.oid,
          size: files.get(full)?.content.length ?? 0,
        };
      }),
    );
  }

  // --- history ------------------------------------------------------------------------------

  #history(
    repo: RepositoryInfo,
    path: RepoRelativePath,
    opts: {
      readonly follow: boolean;
      readonly limit?: number;
      readonly skip?: number;
      readonly since?: Revspec;
    },
    o: CallOptions | undefined,
  ): ResultStream<FileHistoryEntry> {
    return this.#stream('history.history', repo, o, (): Result<readonly FileHistoryEntry[]> => {
      const d = this.#d();
      let start: Oid | undefined = d.head;
      if (opts.since !== undefined) {
        const r = this.#resolve(opts.since);
        if (!r.ok) return r;
        start = r.value;
      }
      if (start === undefined) return ok([]);
      const out: FileHistoryEntry[] = [];
      let current: string = path;
      let skipped = 0;
      for (const oid of d.index.walk([start], [], 'date')) {
        const c = d.index.get(oid);
        if (c === undefined) continue;
        const here = this.#filesOf(oid);
        const parentOid = c.parents[0];
        const there =
          parentOid === undefined ? new Map<string, SideFile>() : this.#filesOf(parentOid);
        const now = here.get(current);
        const before = there.get(current);
        let entry: Omit<FileHistoryEntry, 'commit'> | undefined;
        if (now !== undefined && before === undefined) {
          const source = opts.follow
            ? [...there.entries()].find(
                ([p, f]) => !here.has(p) && bytesEqual(f.content, now.content),
              )?.[0]
            : undefined;
          const rel = scenarioPath(current);
          entry =
            source === undefined
              ? { path: rel, status: 'A' }
              : { path: rel, previousPath: scenarioPath(source), status: 'R' };
          if (source !== undefined) current = source;
        } else if (now === undefined && before !== undefined) {
          entry = { path: scenarioPath(current), status: 'D' };
        } else if (
          now !== undefined &&
          before !== undefined &&
          (!bytesEqual(now.content, before.content) || now.mode !== before.mode)
        ) {
          entry = {
            path: scenarioPath(current),
            status: (now.mode === '120000') !== (before.mode === '120000') ? 'T' : 'M',
          };
        }
        if (entry === undefined) continue;
        if (opts.skip !== undefined && skipped < opts.skip) {
          skipped++;
          continue;
        }
        out.push({ commit: toSummary(c), ...entry });
        if (opts.limit !== undefined && out.length >= opts.limit) break;
      }
      return ok(out);
    });
  }

  // --- config -------------------------------------------------------------------------------

  #configPort(): ConfigPort {
    return {
      list: (repo, o) =>
        this.#run('config.list', repo, o, (): Result<readonly ConfigEntry[]> =>
          ok(
            repo === null
              ? this.#data.config.filter((e) => e.scope === 'system' || e.scope === 'global')
              : this.#data.config.slice(),
          ),
        ),
      get: (repo, key, o) =>
        this.#run('config.get', repo, o, (): Result<string | null> => {
          if (!validConfigKey(key)) return invalidKey(key);
          const matches = this.#data.config.filter((e) => sameConfigKey(e.key, key));
          return ok(matches[matches.length - 1]?.value ?? null);
        }),
      set: (repo, key, value, scope, o) =>
        this.#run('config.set', repo, o, (): Result<undefined> => {
          if (!validConfigKey(key)) return invalidKey(key);
          this.#data.config = this.#data.config.filter(
            (e) => !(e.scope === scope && sameConfigKey(e.key, key)),
          );
          this.#data.config.push({ key, value, scope, origin: this.#originOf(scope) });
          return ok(undefined);
        }),
      unset: (repo, key, scope, o) =>
        this.#run('config.unset', repo, o, (): Result<undefined> => {
          if (!validConfigKey(key)) return invalidKey(key);
          this.#data.config = this.#data.config.filter(
            (e) => !(e.scope === scope && sameConfigKey(e.key, key)),
          );
          return ok(undefined);
        }),
    };
  }

  #originOf(scope: ConfigScope): string {
    const sep = this.#data.repo.gitDir.includes('\\') ? '\\' : '/';
    switch (scope) {
      case 'local':
        return `file:${this.#data.repo.commonDir}${sep}config`;
      case 'worktree':
        return `file:${this.#data.repo.gitDir}${sep}config.worktree`;
      case 'global':
        return 'file:~/.gitconfig';
      default:
        return assertNever(scope);
    }
  }
}

/** `r` without the fields only `refs.enrich` fills. */
function cheapRef(r: Ref): Ref {
  const copy: { -readonly [K in keyof Ref]: Ref[K] } = { ...r };
  delete copy.annotation;
  delete copy.aheadBehindHead;
  return copy;
}

function invalidKey(key: string): Result<never> {
  return fakeErr('InvalidArgument', 'readModel.configKey', 'Invalid config key.', { key });
}
