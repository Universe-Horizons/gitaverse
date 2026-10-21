/**
 * Ignore management (F-051): add a pattern to the root `.gitignore`, a nested `.gitignore` or
 * `.git/info/exclude` (existing lines and line endings are preserved), and stop tracking files.
 * Undo writes the captured file content back (refusing when the file changed since).
 */
import { z } from 'zod';

import { joinRepoPath, parseRepoRelativePath, type RepoPath } from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandContext } from '../../commands/index.js';
import {
  localFail,
  message,
  must,
  noWarnings,
  opts,
  pathspecs,
  relPathSchema,
  undoConflict,
  unit,
} from '../internal/support.js';
import type { IgnoreAddParams, StopTrackingParams } from '../types.js';

import type { LocalHandlerDeps } from './deps.js';
import type { LocalHandler } from './handler.js';

/** Where an ignore line goes. */
export interface IgnoreTarget {
  /** Directory holding the file (created when missing). */
  readonly dir: RepoPath;
  /** The file itself. */
  readonly file: RepoPath;
  /** What the result reports: repository-relative, or `info/exclude` (relative to the git dir). */
  readonly display: string;
  /** The line to add. */
  readonly line: string;
  /** Additive: for a nested target, the directory relative to the worktree (`/`-separated). */
  readonly relDir?: string;
}

const globChars = /[*?[\]\\]/;

/**
 * Resolves `p` to a file and a line. `nested` puts `dir/name` into `dir/.gitignore` as the
 * anchored `/name` (a pattern without a directory goes to the root file).
 */
export function ignoreTarget(
  info: { readonly worktree: RepoPath | null; readonly commonDir: RepoPath },
  p: IgnoreAddParams,
): Result<IgnoreTarget> {
  if (p.file === 'exclude') {
    return ok({
      dir: joinRepoPath(info.commonDir, must(parseRepoRelativePath('info'))),
      file: joinRepoPath(info.commonDir, must(parseRepoRelativePath('info/exclude'))),
      display: 'info/exclude',
      line: p.pattern,
    });
  }
  const root = info.worktree;
  if (root === null) {
    return localFail('PreconditionFailed', 'bareRepository', 'The repository has no worktree.');
  }
  const atRoot = (line: string): Result<IgnoreTarget> =>
    ok({
      dir: root,
      file: joinRepoPath(root, must(parseRepoRelativePath('.gitignore'))),
      display: '.gitignore',
      line,
    });
  if (p.file === 'root') return atRoot(p.pattern);
  const isDir = p.pattern.endsWith('/');
  const bare = p.pattern.replace(/^\/+/, '').replace(/\/+$/, '');
  const slash = bare.lastIndexOf('/');
  if (slash < 0) return atRoot(p.pattern);
  const dir = bare.slice(0, slash);
  const name = bare.slice(slash + 1);
  const dirRel = parseRepoRelativePath(dir);
  if (globChars.test(dir) || !dirRel.ok || p.pattern.startsWith('!')) {
    return localFail(
      'InvalidArgument',
      'ignore.nestedPattern',
      'A nested pattern needs a plain directory path.',
      {
        pattern: p.pattern,
      },
    );
  }
  return ok({
    dir: joinRepoPath(root, dirRel.value),
    file: joinRepoPath(root, must(parseRepoRelativePath(`${dir}/.gitignore`))),
    display: `${dir}/.gitignore`,
    line: `/${name}${isDir ? '/' : ''}`,
    relDir: dir,
  });
}

function isWithin(real: string, rootReal: string): boolean {
  if (real === rootReal) return true;
  const base = /[\\/]$/.test(rootReal) ? rootReal : null;
  if (base !== null) return real.startsWith(base);
  return real.startsWith(`${rootReal}/`) || real.startsWith(`${rootReal}\\`);
}

/**
 * For a nested target: the closest existing directory on the way to `t.dir` must resolve inside
 * the worktree, so a symlinked directory cannot redirect the write outside it (git does not read
 * `.gitignore` files behind a symlink anyway).
 */
async function checkInsideWorktree(
  fs: FileSystemPort,
  ctx: CommandContext,
  t: IgnoreTarget,
): AsyncResult<void> {
  const root = ctx.session.info.worktree;
  if (t.relDir === undefined || root === null) return ok(undefined);
  const rootReal = await fs.realpath(root, opts(ctx));
  if (!rootReal.ok) return rootReal;
  const parts = t.relDir.split('/');
  for (let k = parts.length; k > 0; k--) {
    const rel = parseRepoRelativePath(parts.slice(0, k).join('/'));
    if (!rel.ok) return rel;
    const candidate = joinRepoPath(root, rel.value);
    const st = await fs.stat(candidate, opts(ctx));
    if (!st.ok) return st;
    if (st.value === null) continue;
    const real = await fs.realpath(candidate, opts(ctx));
    if (!real.ok) return real;
    if (!isWithin(real.value, rootReal.value)) {
      return localFail(
        'InvalidArgument',
        'ignore.outsideWorktree',
        'The directory {dir} leads outside the worktree.',
        { dir: t.display },
      );
    }
    return ok(undefined);
  }
  return ok(undefined);
}

/** `content` with `line` appended (same line endings), or `null` when it is already there. */
export function appendIgnoreLine(content: string | null, line: string): string | null {
  const existing = content ?? '';
  if (existing.split(/\r?\n/).some((l) => l.trimEnd() === line)) return null;
  const eol = existing.includes('\r\n') ? '\r\n' : '\n';
  const base = existing === '' || existing.endsWith('\n') ? existing : `${existing}${eol}`;
  return `${base}${line}${eol}`;
}

async function readOptional(
  fs: FileSystemPort,
  file: string,
  ctx: CommandContext,
): AsyncResult<string | null> {
  const r = await fs.readText(file, opts(ctx));
  if (r.ok) return r;
  return r.error.code === 'NotFound' ? ok(null) : r;
}

async function writeOptional(
  fs: FileSystemPort,
  t: IgnoreTarget,
  content: string | null,
  ctx: CommandContext,
): AsyncResult<void> {
  if (content === null) return fs.remove(t.file, { recursive: false }, opts(ctx));
  const d = await fs.mkdirp(t.dir, opts(ctx));
  if (!d.ok) return d;
  return fs.writeFileAtomic(t.file, content, opts(ctx));
}

/** Replaces `expected` by `next`, refusing when the file holds something else now. */
async function swapContent(
  fs: FileSystemPort,
  ctx: CommandContext,
  p: IgnoreAddParams,
  expected: string | null,
  next: string | null,
): AsyncResult<void> {
  const t = ignoreTarget(ctx.session.info, p);
  if (!t.ok) return t;
  const now = await readOptional(fs, t.value.file, ctx);
  if (!now.ok) return now;
  if (now.value !== expected) return undoConflict('file', { file: t.value.display });
  return writeOptional(fs, t.value, next, ctx);
}

const patternSchema = z
  .string()
  .min(1)
  .max(4096)
  .refine(
    (s) => !/[\r\n\0]/.test(s) && s.trim() !== '' && !s.startsWith('#'),
    'one gitignore pattern',
  );

const addSchema = z.object({
  pattern: patternSchema,
  file: z.enum(['root', 'nested', 'exclude']).default('root'),
});

/** The `ignore.add` handler. */
export function ignoreAddHandler(deps: LocalHandlerDeps): LocalHandler<'ignore.add'> {
  const { fs } = deps;
  return {
    type: 'ignore.add',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    allowDuringOperation: true,
    schema: addSchema,
    describe: (p) =>
      message('ignore.add.describe', `Ignore ${p.pattern}`, { pattern: p.pattern, file: p.file }),
    touches: () => ['worktree'],
    refsTouched: () => [],
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const t = ignoreTarget(ctx.session.info, p);
      if (!t.ok) return t;
      const inside = await checkInsideWorktree(fs, ctx, t.value);
      return inside.ok ? ok([]) : inside;
    },
    async execute(ctx, p) {
      const t = ignoreTarget(ctx.session.info, p);
      if (!t.ok) return t;
      const previous = await readOptional(fs, t.value.file, ctx);
      if (!previous.ok) return previous;
      const next = appendIgnoreLine(previous.value, t.value.line);
      if (next === null) {
        return ok({
          file: t.value.display,
          line: null,
          previous: previous.value,
          content: previous.value ?? '',
        });
      }
      const w = await writeOptional(fs, t.value, next, ctx);
      if (!w.ok) return w;
      return ok({
        file: t.value.display,
        line: t.value.line,
        previous: previous.value,
        content: next,
      });
    },
    undo: (ctx, p, _snap, r) =>
      r.line === null
        ? Promise.resolve(ok(undefined))
        : swapContent(fs, ctx, p, r.content, r.previous),
    async redo(ctx, p, _snap, r) {
      if (r.line === null) return ok(r);
      const x = await swapContent(fs, ctx, p, r.previous, r.content);
      return x.ok ? ok(r) : x;
    },
  };
}

const stopTrackingSchema = z.object({ paths: z.array(relPathSchema).min(1) });

/** `ignore.stopTracking`: `git rm --cached` (the files stay); undo restores the index. */
export const stopTrackingHandler: LocalHandler<'ignore.stopTracking'> = {
  type: 'ignore.stopTracking',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: true,
  schema: stopTrackingSchema,
  describe: (p: StopTrackingParams) =>
    message('ignore.stopTracking.describe', `Stop tracking ${String(p.paths.length)} file(s)`, {
      count: p.paths.length,
    }),
  touches: () => ['index'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  preconditions: noWarnings,
  execute: (ctx, p) =>
    unit(
      ctx.engine.workingTree.removeFromIndex(
        ctx.session.info,
        pathspecs(p.paths),
        { cached: true },
        opts(ctx),
      ),
    ),
};
