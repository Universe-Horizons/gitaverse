/**
 * Resolving conflicted paths (F-091 to F-093): take a whole side, write a merged result (the
 * editable output pane) or a deletion, mark paths resolved. These commands are not journaled:
 * the unmerged index cannot be snapshotted, and undoing the operation (abort) discards them.
 */
import { z } from 'zod';

import {
  hasMarkers,
  joinRepoPath,
  parseRepoPath,
  type RepoRelativePath,
  type RepositoryInfo,
} from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandContext, Warning } from '../../commands/index.js';
import {
  message,
  needWorktree,
  opts,
  relPath,
  relPathSchema,
  rewriteFail,
  warning,
} from '../internal/support.js';
import type { ConflictEntry, RewritePorts } from '../ports.js';
import type { ResolvedResult, RewriteHandler } from '../types.js';

import { portsFor, type RewriteHandlerDeps } from './common.js';

const conflictAreas = ['index', 'worktree'] as const;

/** Largest file the leftover-marker check reads. */
const markerCheckMaxBytes = 16 * 1024 * 1024;

const pathsSchema = z.array(relPathSchema).min(1).max(100_000);

async function conflicted(
  ctx: CommandContext,
  ports: RewritePorts,
): AsyncResult<ReadonlyMap<string, ConflictEntry>> {
  const r = await ports.conflicts.list(ctx.session.info, opts(ctx));
  if (!r.ok) return r;
  return ok(new Map<string, ConflictEntry>(r.value.map((e) => [e.path, e])));
}

/** `NotFound` unless every path is conflicted (nothing changes then). */
function requireConflicted(
  map: ReadonlyMap<string, ConflictEntry>,
  paths: readonly string[],
): Result<void> {
  const missing = paths.find((p) => !map.has(p));
  if (missing !== undefined) {
    return rewriteFail('NotFound', 'conflict.notConflicted', 'The path is not conflicted.', {
      path: missing,
    });
  }
  return ok(undefined);
}

async function remaining(ctx: CommandContext, ports: RewritePorts): AsyncResult<number> {
  const r = await ports.conflicts.list(ctx.session.info, opts(ctx));
  return r.ok ? ok(r.value.length) : r;
}

async function precheck(ctx: CommandContext): AsyncResult<readonly Warning[]> {
  const wt = needWorktree(ctx.session.info);
  return wt.ok ? ok([]) : wt;
}

const takeSideSchema = z.object({
  paths: pathsSchema,
  side: z.enum(['ours', 'theirs']),
});

/** The `conflict.takeSide` handler (F-091): the whole current or incoming version. */
export function takeSideHandler(deps: RewriteHandlerDeps): RewriteHandler<'conflict.takeSide'> {
  return {
    type: 'conflict.takeSide',
    kind: 'rewrite',
    undoable: false,
    cancellable: 'queued-only',
    schema: takeSideSchema,
    allowDuringOperation: true,
    describe: (p) =>
      message(
        p.side === 'ours' ? 'conflict.takeOurs' : 'conflict.takeTheirs',
        `Take ${p.side === 'ours' ? 'current' : 'incoming'} for ${String(p.paths.length)} file(s)`,
        { count: p.paths.length },
      ),
    touches: () => conflictAreas,
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: precheck,
    async execute(ctx, p) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const map = await conflicted(ctx, ports.value);
      if (!map.ok) return map;
      const known = requireConflicted(map.value, p.paths);
      if (!known.ok) return known;
      const r = await ports.value.conflicts.takeSide(
        ctx.session.info,
        p.paths.map(relPath),
        p.side,
        opts(ctx),
      );
      if (!r.ok) return r;
      const left = await remaining(ctx, ports.value);
      if (!left.ok) return left;
      const result: ResolvedResult = { paths: [...p.paths], remaining: left.value };
      return ok(result);
    },
  };
}

const resolveSchema = z.object({
  path: relPathSchema,
  content: z.union([
    z.object({ kind: z.literal('text'), text: z.string().max(256 * 1024 * 1024) }),
    z.object({ kind: z.literal('delete') }),
  ]),
});

/**
 * The absolute path of `rel`, refused (`InvalidArgument`) when its closest existing parent
 * resolves outside the worktree (a symbolic link to elsewhere).
 */
async function insideWorktree(
  fs: FileSystemPort,
  info: RepositoryInfo,
  rel: RepoRelativePath,
  o: { readonly signal: AbortSignal },
): AsyncResult<string> {
  const root = info.worktree;
  if (root === null) return rewriteFail('PreconditionFailed', 'bareRepository', 'No worktree.');
  const abs = joinRepoPath(root, rel);
  const realRoot = await fs.realpath(root, o);
  if (!realRoot.ok) return realRoot;
  const segments = rel.split('/');
  // Walk up from the file's parent to the first directory that exists.
  for (let n = segments.length - 1; n >= 0; n--) {
    const dirRel = segments.slice(0, n).join('/');
    const dir = dirRel === '' ? root : joinRepoPath(root, relPath(dirRel));
    if (!(await fs.exists(dir, o))) continue;
    const real = await fs.realpath(dir, o);
    if (!real.ok) return real;
    const base = realRoot.value.replace(/[\\/]+$/, '');
    const inside =
      real.value === base ||
      real.value.startsWith(`${base}/`) ||
      real.value.startsWith(`${base}\\`);
    if (!inside) {
      return rewriteFail(
        'InvalidArgument',
        'conflict.outside',
        'The path leads outside the worktree.',
        {
          path: rel,
        },
      );
    }
    break;
  }
  return ok(abs);
}

/** The parent directory of a native path. */
function parentOf(abs: string): string {
  const i = Math.max(abs.lastIndexOf('/'), abs.lastIndexOf('\\'));
  return i <= 0 ? abs : abs.slice(0, i);
}

/**
 * The `conflict.resolve` handler (F-092, F-093): writes the merged result of one conflicted file
 * (UTF-8, exactly as given: line endings are the caller's) or deletes it, then marks it
 * resolved. Symbolic link and submodule conflicts are resolved by taking a side instead.
 */
export function resolveHandler(deps: RewriteHandlerDeps): RewriteHandler<'conflict.resolve'> {
  return {
    type: 'conflict.resolve',
    kind: 'rewrite',
    undoable: false,
    cancellable: 'queued-only',
    schema: resolveSchema,
    allowDuringOperation: true,
    describe: (p) => message('conflict.resolve', `Resolve ${p.path}`, { path: p.path }),
    touches: () => conflictAreas,
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: precheck,
    async execute(ctx, p) {
      const fs = deps.fs;
      if (fs === undefined) {
        return rewriteFail(
          'Unsupported',
          'conflict.noFileSystem',
          'Writing files is not available.',
        );
      }
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const map = await conflicted(ctx, ports.value);
      if (!map.ok) return map;
      const entry = map.value.get(p.path);
      if (entry === undefined) {
        return rewriteFail('NotFound', 'conflict.notConflicted', 'The path is not conflicted.', {
          path: p.path,
        });
      }
      if (entry.type !== 'file' && p.content.kind === 'text') {
        return rewriteFail(
          'PreconditionFailed',
          'conflict.notText',
          'Symbolic link and submodule conflicts are resolved by taking a side.',
          { path: p.path, type: entry.type },
        );
      }
      const o = opts(ctx);
      const rel = relPath(p.path);
      const abs = await insideWorktree(fs, ctx.session.info, rel, o);
      if (!abs.ok) return abs;
      if (p.content.kind === 'text') {
        const parent = parseRepoPath(parentOf(abs.value));
        if (parent.ok) {
          const made = await fs.mkdirp(parent.value, o);
          if (!made.ok) return made;
        }
        const written = await fs.writeFileAtomic(
          abs.value,
          new TextEncoder().encode(p.content.text),
          o,
        );
        if (!written.ok) return written;
      } else {
        const removed = await fs.remove(abs.value, { recursive: false }, o);
        if (!removed.ok) return removed;
      }
      const marked = await ports.value.conflicts.markResolved(ctx.session.info, [rel], o);
      if (!marked.ok) return marked;
      const left = await remaining(ctx, ports.value);
      if (!left.ok) return left;
      return ok({ paths: [p.path], remaining: left.value });
    },
  };
}

const markSchema = z.object({ paths: pathsSchema });

/** Warnings for text files that still hold conflict markers (best effort; never fails). */
async function markerWarnings(
  ctx: CommandContext,
  fs: FileSystemPort | undefined,
  map: ReadonlyMap<string, ConflictEntry>,
  paths: readonly string[],
): AsyncResult<readonly Warning[]> {
  if (fs === undefined || ctx.session.info.worktree === null) return ok([]);
  const o = opts(ctx);
  const left: string[] = [];
  for (const p of paths) {
    if (map.get(p)?.type !== 'file') continue;
    const abs = joinRepoPath(ctx.session.info.worktree, relPath(p));
    const st = await fs.stat(abs, o);
    if (!st.ok) {
      if (st.error.code === 'Cancelled' || st.error.code === 'Timeout') return st;
      continue;
    }
    if (st.value === null || st.value.size > markerCheckMaxBytes) continue;
    const text = await fs.readText(abs, o);
    if (text.ok && hasMarkers(text.value)) left.push(p);
  }
  return ok(
    left.length === 0
      ? []
      : [
          warning('conflict.markersRemain', 'Some resolved files still contain conflict markers.', {
            paths: left.join(','),
          }),
        ],
  );
}

/** The `conflict.markResolved` handler: stages the worktree state of the paths. */
export function markResolvedHandler(
  deps: RewriteHandlerDeps,
): RewriteHandler<'conflict.markResolved'> {
  return {
    type: 'conflict.markResolved',
    kind: 'rewrite',
    undoable: false,
    cancellable: 'queued-only',
    schema: markSchema,
    allowDuringOperation: true,
    describe: (p) =>
      message('conflict.markResolved', `Mark ${String(p.paths.length)} file(s) resolved`, {
        count: p.paths.length,
      }),
    touches: () => conflictAreas,
    refsTouched: () => [],
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const map = await conflicted(ctx, ports.value);
      if (!map.ok) return map;
      const known = requireConflicted(map.value, p.paths);
      if (!known.ok) return known;
      return markerWarnings(ctx, deps.fs, map.value, p.paths);
    },
    async execute(ctx, p) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const r = await ports.value.conflicts.markResolved(
        ctx.session.info,
        p.paths.map(relPath),
        opts(ctx),
      );
      if (!r.ok) return r;
      const left = await remaining(ctx, ports.value);
      if (!left.ok) return left;
      return ok({ paths: [...p.paths], remaining: left.value });
    },
  };
}
