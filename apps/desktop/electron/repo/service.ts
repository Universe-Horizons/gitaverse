// The main process's side of the bridge: calls the headless core and returns view models.
import { readFile, stat } from 'node:fs/promises';
import { isAbsolute, join } from 'node:path';

import type { ApiClient, CommitSummaryDto, ErrorDto, FileDiffDto } from '@git-averse/api';
import { renderMessage, type HostEvents, type HostMethods } from '@git-averse/host-node';

import type {
  BridgeResult,
  CommitDetail,
  DiffTarget,
  FileDiff,
  JournalEntry,
  OpOutcome,
  RecentRepository,
  RepoOp,
  RepoSnapshot,
} from '../../shared/bridge.js';
import type { Churn, DiffLine, FileChange, FileStatus, Hunk } from '../../src/model/types.js';

import { authorKey, buildSnapshot, makeAuthor } from './layout.js';

export type CoreClient = ApiClient<HostMethods, HostEvents>;

/** Commits loaded when a repository opens; "Load older" adds more. */
export const DEFAULT_LIMIT = 600;
const PAGE = 1000;
const CHURN_CONCURRENCY = 4;
/** Largest untracked file shown as an all-added diff. */
const MAX_UNTRACKED_BYTES = 512 * 1024;

interface Ok<T> {
  readonly ok: true;
  readonly value: T;
}
interface Failure {
  readonly ok: false;
  readonly error: ErrorDto;
}

function fail(e: ErrorDto): { ok: false; error: { code: string; message: string } } {
  return { ok: false, error: { code: e.code, message: renderMessage(e.message) } };
}

function ok<T>(value: T): BridgeResult<T> {
  return { ok: true, value };
}

function toStatus(s: string): FileStatus {
  return s === 'A' || s === 'D' || s === 'R' || s === 'C' ? s : 'M';
}

export function toHunks(d: FileDiffDto): Hunk[] {
  return d.hunks.map((h) => {
    const head = `@@ -${h.header.oldStart},${h.header.oldLines} +${h.header.newStart},${h.header.newLines} @@`;
    const lines: DiffLine[] = h.lines.map((l) => [
      l.kind === 'add' ? '+' : l.kind === 'del' ? '-' : ' ',
      l.oldNo ?? null,
      l.newNo ?? null,
      l.text,
    ]);
    return { h: h.header.section ? `${head} ${h.header.section}` : head, lines };
  });
}

/** A text file as one all-added hunk (untracked files have no git diff). */
export function addedFileHunk(text: string): Hunk[] {
  const lines = text.replace(/\r\n/g, '\n').split('\n');
  if (lines[lines.length - 1] === '') lines.pop();
  if (!lines.length) return [];
  return [
    {
      h: `@@ -0,0 +1,${lines.length} @@`,
      lines: lines.map((t, i): DiffLine => ['+', null, i + 1, t]),
    },
  ];
}

/**
 * The message body without its trailer block (`Co-authored-by:`, `Signed-off-by:`, …): the
 * details panel shows co-authors as avatars, so the raw lines would only repeat them.
 */
export function bodyWithoutTrailers(body: string): string {
  const paragraphs = body.trim().split(/\n\s*\n/);
  const last = paragraphs[paragraphs.length - 1] ?? '';
  const lines = last.split('\n').filter((l) => l.trim() !== '');
  const isTrailers = lines.length > 0 && lines.every((l) => /^[A-Za-z][A-Za-z0-9-]*:\s+\S/.test(l));
  return (isTrailers ? paragraphs.slice(0, -1) : paragraphs).join('\n\n').trim();
}

export class RepoService {
  /** Commits to load per repository (grows with "Load older"). */
  readonly #limits = new Map<string, number>();
  readonly #paths = new Map<string, string>();

  constructor(private readonly client: CoreClient) {}

  async recents(): Promise<BridgeResult<readonly RecentRepository[]>> {
    const [recents, favourites] = await Promise.all([
      this.client.call('appstate.get', { key: 'recents' }),
      this.client.call('appstate.get', { key: 'favourites' }),
    ]);
    if (!recents.ok) return fail(recents.error);
    const favs = new Set(
      favourites.ok && favourites.value.key === 'favourites'
        ? favourites.value.value.map((f) => f.path)
        : [],
    );
    if (recents.value.key !== 'recents') return ok([]);
    return ok(
      recents.value.value.map((r) => ({
        path: r.path,
        name: r.alias ?? r.path.split(/[\\/]/).filter(Boolean).pop() ?? r.path,
        lastOpenedAt: r.lastOpenedAt,
        missing: r.missing,
        favourite: favs.has(r.path),
      })),
    );
  }

  async open(path: string): Promise<BridgeResult<RepoSnapshot>> {
    if (!isAbsolute(path)) {
      return {
        ok: false,
        error: { code: 'InvalidArgument', message: `Not an absolute path: ${path}` },
      };
    }
    const opened = await this.client.call('repos.open', { path });
    if (!opened.ok) return fail(opened.error);
    const { repoId, info } = opened.value;
    const root = info.worktree ?? info.gitDir;
    this.#paths.set(repoId, root);
    this.#limits.set(repoId, DEFAULT_LIMIT);
    await this.client.call('appstate.set', { key: 'recents', op: 'touch', path: root });
    return this.snapshot(repoId);
  }

  async close(repoId: string): Promise<void> {
    this.#limits.delete(repoId);
    this.#paths.delete(repoId);
    await this.client.call('repos.close', { repoId });
  }

  async #commits(
    repoId: string,
    limit: number,
  ): Promise<Ok<{ items: CommitSummaryDto[]; complete: boolean }> | Failure> {
    const items: CommitSummaryDto[] = [];
    let cursor: string | undefined;
    for (;;) {
      const page = await this.client.call('commits.search', {
        repoId,
        query: { refs: 'all' },
        limit: Math.min(PAGE, limit - items.length),
        ...(cursor === undefined ? {} : { cursor }),
      });
      if (!page.ok) return page;
      items.push(...page.value.items);
      cursor = page.value.next;
      if (cursor === undefined) return { ok: true, value: { items, complete: true } };
      if (items.length >= limit) return { ok: true, value: { items, complete: false } };
    }
  }

  /** Reloads everything the window shows. `limit` (when given) changes how many commits load. */
  async snapshot(repoId: string, limit?: number): Promise<BridgeResult<RepoSnapshot>> {
    if (limit !== undefined) this.#limits.set(repoId, limit);
    const n = this.#limits.get(repoId) ?? DEFAULT_LIMIT;
    const path = this.#paths.get(repoId) ?? '';
    const [refs, status, journal] = await Promise.all([
      this.client.call('refs.list', { repoId }),
      this.client.call('status.get', { repoId }),
      this.client.call('undo.entries', { repoId }),
    ]);
    if (!refs.ok) return fail(refs.error);
    if (!status.ok) return fail(status.error);
    // An unborn branch has no history to search.
    const commits =
      refs.value.head.kind === 'unborn' && refs.value.local.length === 0
        ? ({ ok: true, value: { items: [], complete: true } } as const)
        : await this.#commits(repoId, n);
    if (!commits.ok) return fail(commits.error);
    const entries: JournalEntry[] = journal.ok
      ? journal.value.entries.map((e) => ({
          id: e.id,
          label: renderMessage(e.description),
          undone: e.status === 'undone',
        }))
      : [];
    return ok(
      buildSnapshot({
        repoId,
        path,
        commits: commits.value.items,
        complete: commits.value.complete,
        refs: refs.value,
        status: status.value,
        journal: entries,
      }),
    );
  }

  async details(repoId: string, oid: string): Promise<BridgeResult<CommitDetail>> {
    const r = await this.client.call('commit.details', { repoId, oid });
    if (!r.ok) return fail(r.error);
    const d = r.value;
    const files: FileChange[] = d.files.files.map((f) => ({ p: f.path, s: toStatus(f.status) }));
    const authors: Record<string, ReturnType<typeof makeAuthor>> = {};
    const co = d.coAuthors.map((a) => {
      const key = authorKey(a.email, a.name);
      authors[key] = makeAuthor(a.name, a.email);
      return key;
    });
    const sig = d.signature ?? d.commit.signature;
    return ok({
      oid,
      body: bodyWithoutTrailers(d.commit.body),
      files,
      churn: {
        add: d.files.files.reduce((s, f) => s + (f.additions ?? 0), 0),
        del: d.files.files.reduce((s, f) => s + (f.deletions ?? 0), 0),
        files: files.length,
      },
      coAuthors: co,
      authors,
      signed: sig?.state === 'good',
    });
  }

  /** Lines and files changed per commit (merges compare with their first parent). */
  async churn(
    repoId: string,
    oids: readonly string[],
  ): Promise<BridgeResult<Record<string, Churn>>> {
    const out: Record<string, Churn> = {};
    const queue = [...oids];
    const worker = async (): Promise<void> => {
      for (let oid = queue.shift(); oid !== undefined; oid = queue.shift()) {
        const r = await this.client.call('diff.summary', {
          repoId,
          spec: { kind: 'commit', oid, parent: 'first' },
          options: { renames: true },
        });
        if (!r.ok) continue;
        const files = r.value.files;
        out[oid] = {
          add: files.reduce((s, f) => s + (f.additions ?? 0), 0),
          del: files.reduce((s, f) => s + (f.deletions ?? 0), 0),
          files: files.length,
        };
      }
    };
    await Promise.all(Array.from({ length: CHURN_CONCURRENCY }, worker));
    return ok(out);
  }

  async diff(repoId: string, target: DiffTarget, path: string): Promise<BridgeResult<FileDiff>> {
    const spec =
      target.kind === 'commit'
        ? ({ kind: 'commit', oid: target.oid, parent: 'first' } as const)
        : target.kind === 'staged'
          ? ({ kind: 'index' } as const)
          : ({ kind: 'worktree' } as const);
    const r = await this.client.call('diff.file', {
      repoId,
      spec,
      path,
      options: { renames: true },
    });
    if (!r.ok) {
      // An untracked file is not in git's diff; show it as all-added from disk.
      if (target.kind === 'unstaged' && r.error.code === 'NotFound')
        return this.#untracked(repoId, path);
      return fail(r.error);
    }
    const hunks = toHunks(r.value);
    if (!hunks.length && target.kind === 'unstaged' && !r.value.binary)
      return this.#untracked(repoId, path);
    return ok({
      path,
      hunks,
      binary: r.value.binary,
      ...(r.value.binary
        ? { note: 'Binary file' }
        : r.value.truncated
          ? { note: 'Diff truncated' }
          : {}),
    });
  }

  async #untracked(repoId: string, path: string): Promise<BridgeResult<FileDiff>> {
    const root = this.#paths.get(repoId);
    if (root === undefined) return ok({ path, hunks: [], binary: false, note: 'No changes' });
    const abs = join(root, path);
    try {
      const info = await stat(abs);
      if (!info.isFile()) return ok({ path, hunks: [], binary: false, note: 'Not a regular file' });
      if (info.size > MAX_UNTRACKED_BYTES)
        return ok({ path, hunks: [], binary: false, note: 'File too large to show' });
      const bytes = await readFile(abs);
      if (bytes.includes(0)) return ok({ path, hunks: [], binary: true, note: 'Binary file' });
      return ok({ path, hunks: addedFileHunk(bytes.toString('utf8')), binary: false });
    } catch {
      return ok({ path, hunks: [], binary: false, note: 'No changes' });
    }
  }

  async run(repoId: string, op: RepoOp): Promise<BridgeResult<OpOutcome>> {
    const r = await this.#call(repoId, op);
    if (!r.ok) return fail(r.error);
    const snap = await this.snapshot(repoId);
    if (!snap.ok) return snap;
    const warnings = r.value.warnings.map((w) =>
      typeof w === 'string' ? w : renderMessage(w.message),
    );
    const conflicts = snap.value.conflicted.length > 0;
    return ok({ message: '', warnings, conflicts, snapshot: snap.value });
  }

  async #call(
    repoId: string,
    op: RepoOp,
  ): Promise<Ok<{ warnings: readonly (string | { message: ErrorDto['message'] })[] }> | Failure> {
    const c = this.client;
    const sel = (path: string, hunks: readonly { hunk: number; lines?: readonly number[] }[]) => ({
      path,
      hunks: hunks.map((h) =>
        h.lines?.length ? { index: h.hunk, lines: [...h.lines] } : { index: h.hunk },
      ),
    });
    const paths = (p: readonly string[] | 'all'): string[] | 'all' =>
      p === 'all' ? 'all' : [...p];
    switch (op.type) {
      case 'stage':
        return c.call('staging.stage', { repoId, paths: paths(op.paths) });
      case 'unstage':
        return c.call('staging.unstage', { repoId, paths: paths(op.paths) });
      case 'discard':
        return c.call('staging.discard', {
          repoId,
          target: { kind: 'paths', paths: [...op.paths] },
          untracked: true,
        });
      case 'stageHunks':
        return c.call('staging.stageHunks', { repoId, selection: sel(op.path, op.hunks) });
      case 'unstageHunks':
        return c.call('staging.unstageHunks', { repoId, selection: sel(op.path, op.hunks) });
      case 'discardHunks':
        return c.call('staging.discard', {
          repoId,
          target: { kind: 'hunks', selection: sel(op.path, op.hunks) },
        });
      case 'commit':
        return c.call('commit.create', {
          repoId,
          message: op.message,
          amend: op.amend,
          noVerify: op.noVerify,
        });
      case 'checkout':
        return c.call('branch.checkout', {
          repoId,
          target: op.target,
          policy: op.policy ?? 'refuse',
          ...(op.detach ? { detach: true } : {}),
        });
      case 'createBranch': {
        const created = await c.call('branch.create', { repoId, name: op.name, startPoint: op.at });
        if (!created.ok || !op.checkout) return created;
        return c.call('branch.checkout', { repoId, target: op.name, policy: 'refuse' });
      }
      case 'deleteBranch':
        return c.call('branch.delete', { repoId, names: [op.name], force: op.force });
      case 'createTag':
        return c.call('tag.create', { repoId, name: op.name, target: op.at });
      case 'stashPush':
        return c.call('stash.push', {
          repoId,
          includeUntracked: true,
          ...(op.message === undefined ? {} : { message: op.message }),
        });
      case 'stashPop':
        return c.call('stash.pop', { repoId, index: op.index });
      case 'stashApply':
        return c.call('stash.apply', { repoId, index: op.index });
      case 'stashDrop':
        return c.call('stash.drop', { repoId, indices: [op.index] });
      case 'fetch':
        return c.call('fetch.run', { repoId, remotes: 'all', prune: true });
      case 'pull':
        return c.call('pull.run', { repoId, mode: op.mode, autostash: true });
      case 'push':
        return c.call('push.run', {
          repoId,
          force: op.force ? 'lease' : false,
          ...(op.setUpstream === undefined ? {} : { setUpstream: op.setUpstream }),
        });
      case 'cherryPick':
        return c.call('cherryPick.run', { repoId, oids: [op.oid] });
      case 'revert':
        return c.call('history.revert', { repoId, oids: [op.oid] });
      case 'reset':
        return c.call('history.reset', { repoId, target: op.oid, mode: op.mode });
      case 'merge':
        return c.call('merge.run', { repoId, source: op.source });
      case 'rebase':
        return c.call('rebase.run', { repoId, range: { upstream: op.onto }, autostash: true });
      case 'continue':
        return c.call('operation.continue', { repoId });
      case 'abort':
        return c.call('operation.abort', { repoId });
      case 'skip':
        return c.call('operation.skip', { repoId });
      case 'undo':
        return c.call('undo.undo', { repoId });
      case 'redo':
        return c.call('undo.redo', { repoId });
    }
  }
}
