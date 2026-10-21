/**
 * The `file.write` command: write one worktree file (optionally staging it) as one undoable step.
 *
 * Undo (custom, compare-and-swap, idempotent): HEAD must be where the snapshot left it, the
 * index must be the tree the save produced and the file must still hold what the save wrote
 * (otherwise `UndoConflict`, nothing changes); then the index is read back from the snapshot and
 * the file is restored, from the backup commit when it was dirty, deleted when the save created
 * it (with the directories it created, when empty) and checked out from the restored index when
 * it was clean. A repeated undo after a partial failure accepts the already-restored state.
 * Redo checks the same preconditions the other way round and writes again without a new
 * snapshot, so the original backup stays valid for the next undo.
 */
import { z } from 'zod';

import {
  joinRepoPath,
  parseRepoRelativePath,
  parseRevspec,
  type RepoPath,
  type RepoRelativePath,
} from '@git-averse/domain';
import { err, ok, type AsyncResult, type ErrorDetails, type Result } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

import type { CommandContext, CommandHandler, RepoSnapshot, Warning } from '../commands/index.js';

import { encodeContent } from './codec.js';
import { fingerprint } from './fingerprint.js';
import { locate, resolveWorktreePath, type Located, type WorktreePath } from './paths.js';
import { filesError, filesFail } from './support.js';
import {
  defaultMaxFileBytes,
  fileWriteKind,
  type writableEncodings,
  type writeEols,
  type FileVersion,
  type WrittenFile,
} from './types.js';

/** Parameters of `file.write` (plain JSON; the journal stores them for redo). */
export interface FileWriteParams {
  /** Repository-relative path. */
  readonly path: string;
  readonly content: string;
  readonly encoding: (typeof writableEncodings)[number];
  readonly eol: (typeof writeEols)[number];
  readonly bom: boolean;
  readonly stage: boolean;
  readonly expected?: FileVersion | null | undefined;
}

/** Dependencies of {@link fileWriteHandler}. */
export interface FileWriteDeps {
  readonly fs: FileSystemPort;
  /** Largest file written or overwritten, in bytes (default 16 MiB). */
  readonly maxFileBytes?: number;
}

const relPath = z
  .string()
  .min(1)
  .max(4096)
  .refine((s) => parseRepoRelativePath(s).ok, 'a repository-relative path without `..` or NUL');

const versionSchema = z.object({
  mtimeMs: z.number().finite(),
  size: z.number().int().nonnegative(),
});

/** Parameter schema of `file.write`. */
export const fileWriteSchema: z.ZodType<FileWriteParams, z.ZodTypeDef, unknown> = z.object({
  path: relPath,
  content: z.string(),
  encoding: z.enum(['utf-8', 'utf-16le', 'utf-16be', 'latin1']),
  eol: z.enum(['lf', 'crlf', 'keep']),
  bom: z.boolean().default(false),
  stage: z.boolean().default(false),
  expected: versionSchema.nullable().optional(),
});

const missingBackupCodes: ReadonlySet<string> = new Set([
  'undo.backupTooLarge',
  'undo.backupUnavailable',
]);

/** `Stale` (a save over a changed file) or `UndoConflict` (undo/redo over changed state). */
function unreadable(
  code: 'UndoConflict' | 'Stale',
  what: string,
  extra?: ErrorDetails,
): Result<never> {
  return err(
    filesError(
      code,
      code === 'Stale' ? 'stale' : 'undo.conflict',
      code === 'Stale'
        ? 'The file changed since it was loaded.'
        : 'The repository changed since the save.',
      { what, ...extra },
      false,
    ),
  );
}

/** The handler, built over a file system (it never imports a node module). */
export function fileWriteHandler(deps: FileWriteDeps): FileWriteImpl {
  const { fs } = deps;
  const maxBytes = deps.maxFileBytes ?? defaultMaxFileBytes;
  const opts = (ctx: CommandContext): { readonly signal: AbortSignal } => ({ signal: ctx.signal });

  async function resolve(
    ctx: CommandContext,
    p: FileWriteParams,
  ): AsyncResult<{ readonly wp: WorktreePath; readonly found: Located }> {
    const wp = resolveWorktreePath(ctx.session.info.worktree, p.path);
    if (!wp.ok) return wp;
    const found = await locate(fs, wp.value, opts(ctx));
    if (!found.ok) return found;
    return ok({ wp: wp.value, found: found.value });
  }

  /** Reads the current bytes (`null` when absent), refusing files over the cap. */
  async function currentBytes(
    ctx: CommandContext,
    wp: WorktreePath,
  ): AsyncResult<Uint8Array | null> {
    const st = await fs.stat(wp.abs, opts(ctx));
    if (!st.ok) return st;
    if (st.value === null) return ok(null);
    if (st.value.kind !== 'file') {
      return filesFail('InvalidArgument', 'notAFile', 'The path is not a regular file.', {
        path: wp.rel,
      });
    }
    if (st.value.size > maxBytes) {
      return filesFail('PreconditionFailed', 'tooLarge', 'The file is too large to be edited.', {
        path: wp.rel,
        size: st.value.size,
        max: maxBytes,
      });
    }
    const r = await fs.readFile(wp.abs, opts(ctx));
    if (!r.ok) return r.error.code === 'NotFound' ? ok(null) : r;
    return r;
  }

  async function headMatches(ctx: CommandContext, snap: RepoSnapshot): AsyncResult<void> {
    const h = await ctx.engine.discovery.head(ctx.session.info, opts(ctx));
    if (!h.ok) return h;
    const want = snap.head;
    const same =
      h.value.kind === want.kind &&
      h.value.oid === want.oid &&
      (want.kind === 'branch' ? h.value.ref === want.ref : true);
    return same ? ok(undefined) : unreadable('UndoConflict', 'head');
  }

  /** Writes (and stages) the file; rolls the file back when staging fails. */
  async function perform(
    ctx: CommandContext,
    p: FileWriteParams,
    wp: WorktreePath,
    missingDirs: readonly string[],
    prior: Uint8Array | null,
  ): AsyncResult<WrittenFile> {
    const encoded = encodeContent(p.content, p);
    if (!encoded.ok) return encoded;
    const bytes = encoded.value;
    if (bytes.length > maxBytes) {
      return filesFail('InvalidArgument', 'tooLarge', 'The content is too large to be saved.', {
        path: wp.rel,
        size: bytes.length,
        max: maxBytes,
      });
    }
    const o = opts(ctx);
    const changed = prior === null || !sameBytes(prior, bytes);
    const createdDirs: string[] = [];
    if (changed) {
      const parent = parentDir(wp);
      if (missingDirs.length > 0) {
        const made = await fs.mkdirp(parent, o);
        if (!made.ok) return made;
        createdDirs.push(...missingDirs);
      }
      const w = await fs.writeFileAtomic(wp.abs, bytes, o);
      if (!w.ok) {
        await removeDirs(ctx, wp, createdDirs);
        return w;
      }
    }
    let indexAfter: string | null = null;
    if (p.stage) {
      const st = await ctx.engine.workingTree.stage(ctx.session.info, [{ path: wp.rel }], o);
      if (!st.ok) {
        const rolled = await rollback(ctx, wp, prior, changed, createdDirs);
        return err(
          filesError(
            st.error.code,
            'stageFailed',
            'The file was not staged, and the save was rolled back.',
            { path: wp.rel, rollback: rolled ? 'ok' : 'failed', reason: st.error.message.key },
            st.error.retryable,
          ),
        );
      }
      const tree = await ctx.engine.refUpdate.writeTree(ctx.session.info, {}, o);
      indexAfter = tree.ok ? tree.value : null;
    }
    const version = await versionOf(ctx, wp, bytes.length);
    return ok({
      path: wp.rel,
      created: prior === null,
      changed,
      bytes: bytes.length,
      staged: p.stage,
      createdDirs,
      before: prior === null ? null : fingerprint(prior),
      after: fingerprint(bytes),
      indexAfter,
      version,
    });
  }

  async function versionOf(
    ctx: CommandContext,
    wp: WorktreePath,
    size: number,
  ): Promise<FileVersion> {
    const st = await fs.stat(wp.abs, opts(ctx));
    return st.ok && st.value !== null
      ? { mtimeMs: st.value.mtimeMs, size: st.value.size }
      : { mtimeMs: 0, size };
  }

  async function rollback(
    ctx: CommandContext,
    wp: WorktreePath,
    prior: Uint8Array | null,
    changed: boolean,
    createdDirs: readonly string[],
  ): Promise<boolean> {
    // Rolling back must work even when the command was cancelled meanwhile.
    const o = {};
    if (changed) {
      const r =
        prior === null
          ? await fs.remove(wp.abs, { recursive: false }, o)
          : await fs.writeFileAtomic(wp.abs, prior, o);
      if (!r.ok) return false;
    }
    await removeDirs(ctx, wp, createdDirs);
    return true;
  }

  async function removeDirs(
    _ctx: CommandContext,
    wp: WorktreePath,
    dirs: readonly string[],
  ): Promise<void> {
    for (const rel of [...dirs].reverse()) {
      const parsed = parseRepoRelativePath(rel);
      if (!parsed.ok) continue;
      // Non-recursive: a directory that is not empty (someone added a file) stays.
      await fs.remove(joinRepoPath(wp.root, parsed.value), { recursive: false }, {});
    }
  }

  function parentDir(wp: WorktreePath): RepoPath {
    const idx = wp.rel.lastIndexOf('/');
    return idx < 0
      ? wp.root
      : joinRepoPath(
          wp.root,
          // A prefix of a validated relative path ending before a `/` is a valid relative path.
          wp.rel.slice(0, idx) as RepoRelativePath,
        );
  }

  return {
    type: fileWriteKind,
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    allowDuringOperation: true,
    schema: fileWriteSchema,
    describe: (p) => ({
      key: 'files.write.describe',
      fallback: `Save ${p.path}`,
      params: { path: p.path },
    }),
    touches: (p) => (p.stage ? ['worktree', 'index'] : ['worktree']),
    refsTouched: () => [],
    discardsWorktree: (p) => [{ path: p.path }],
    discardsIgnored: () => true,

    async preconditions(ctx, p): AsyncResult<readonly Warning[]> {
      const r = await resolve(ctx, p);
      if (!r.ok) return r;
      const { wp } = r.value;
      const { found } = r.value;
      if (found.symlink) {
        return filesFail('InvalidArgument', 'symlink', 'Symbolic links cannot be written.', {
          path: wp.rel,
        });
      }
      const enc = encodeContent(p.content, p);
      if (!enc.ok) return enc;
      if (enc.value.length > maxBytes) {
        return filesFail('InvalidArgument', 'tooLarge', 'The content is too large to be saved.', {
          path: wp.rel,
          size: enc.value.length,
          max: maxBytes,
        });
      }
      const st = await fs.stat(wp.abs, opts(ctx));
      if (!st.ok) return st;
      if (st.value !== null && st.value.kind !== 'file') {
        return filesFail('InvalidArgument', 'notAFile', 'The path is not a regular file.', {
          path: wp.rel,
        });
      }
      if (p.expected !== undefined) {
        const now = st.value;
        if (p.expected === null && now !== null) {
          return unreadable('Stale', 'created', { path: wp.rel });
        }
        if (p.expected !== null) {
          if (now === null) return unreadable('Stale', 'deleted', { path: wp.rel });
          if (now.mtimeMs !== p.expected.mtimeMs || now.size !== p.expected.size) {
            return unreadable('Stale', 'modified', { path: wp.rel });
          }
        }
      }
      return ok([]);
    },

    async execute(ctx, p): AsyncResult<WrittenFile> {
      const r = await resolve(ctx, p);
      if (!r.ok) return r;
      const prior = await currentBytes(ctx, r.value.wp);
      if (!prior.ok) return prior;
      return perform(ctx, p, r.value.wp, r.value.found.missingDirs, prior.value);
    },

    async undo(ctx, p, snap, result): AsyncResult<void> {
      const r = await resolve(ctx, p);
      if (!r.ok) return r;
      const { wp } = r.value;
      const o = opts(ctx);
      const heads = await headMatches(ctx, snap);
      if (!heads.ok) return heads;
      // Everything that can refuse is checked before anything changes.
      if (result.staged && (!snap.indexCaptured || snap.indexTree === undefined)) {
        return filesFail(
          'PreconditionFailed',
          'undo.noIndex',
          'The index could not be saved before staging, so this cannot be undone safely.',
        );
      }
      const inBackup = snap.backupPaths.includes(wp.rel);
      if (
        result.changed &&
        result.before !== null &&
        !inBackup &&
        snap.warnings.some((w) => missingBackupCodes.has(w.code))
      ) {
        return filesFail(
          'PreconditionFailed',
          'undo.noBackup',
          'The file was not backed up before the save, so this cannot be undone safely.',
        );
      }
      if (result.staged) {
        const tree = await ctx.engine.refUpdate.writeTree(ctx.session.info, {}, o);
        if (!tree.ok) return tree;
        const restored = tree.value === snap.indexTree;
        if (!restored && result.indexAfter !== null && tree.value !== result.indexAfter) {
          return unreadable('UndoConflict', 'index');
        }
      }
      if (result.changed) {
        const now = await currentBytes(ctx, wp);
        if (!now.ok) return now;
        const fp = now.value === null ? null : fingerprint(now.value);
        if (fp !== result.after && fp !== result.before) return unreadable('UndoConflict', 'file');
      }
      // Changes.
      if (result.staged && snap.indexTree !== undefined) {
        const rt = await ctx.engine.refUpdate.readTree(
          ctx.session.info,
          snap.indexTree,
          { reset: true },
          o,
        );
        if (!rt.ok) return rt;
      }
      if (!result.changed) return ok(undefined);
      if (result.before === null) {
        const rm = await fs.remove(wp.abs, { recursive: false }, o);
        if (!rm.ok) return rm;
        await removeDirs(ctx, wp, result.createdDirs);
        return ok(undefined);
      }
      if (inBackup && snap.backup !== undefined) {
        const source = parseRevspec(snap.backup);
        if (!source.ok) return source;
        return ctx.engine.workingTree.restore(
          ctx.session.info,
          source.value,
          [{ path: wp.rel }],
          { staged: false, worktree: true },
          o,
        );
      }
      return ctx.engine.workingTree.discard(
        ctx.session.info,
        [{ path: wp.rel }],
        { staged: false, worktree: true },
        o,
      );
    },

    async redo(ctx, p, snap, result): AsyncResult<WrittenFile> {
      const r = await resolve(ctx, p);
      if (!r.ok) return r;
      const { wp } = r.value;
      const heads = await headMatches(ctx, snap);
      if (!heads.ok) return heads;
      const now = await currentBytes(ctx, wp);
      if (!now.ok) return now;
      const fp = now.value === null ? null : fingerprint(now.value);
      if (fp !== result.before && fp !== result.after) return unreadable('UndoConflict', 'file');
      if (p.stage) {
        const tree = await ctx.engine.refUpdate.writeTree(ctx.session.info, {}, opts(ctx));
        if (!tree.ok) return tree;
        const ok1 = tree.value === snap.indexTree || tree.value === result.indexAfter;
        if (snap.indexTree !== undefined && !ok1) return unreadable('UndoConflict', 'index');
      }
      const redone = await perform(ctx, p, wp, r.value.found.missingDirs, now.value);
      if (!redone.ok) return redone;
      // `before` describes the state the save started from, which redo restored.
      return ok({ ...redone.value, created: result.created, before: result.before });
    },
  };
}

/** The structural shape of the handler (typed parameters; registers as a `CommandHandler`). */
export interface FileWriteImpl {
  readonly type: typeof fileWriteKind;
  readonly kind: 'local';
  readonly undoable: true;
  readonly cancellable: 'queued-only';
  readonly allowDuringOperation: true;
  readonly schema: z.ZodType<FileWriteParams, z.ZodTypeDef, unknown>;
  describe(p: FileWriteParams): ReturnType<CommandHandler['describe']>;
  touches(p: FileWriteParams): readonly ('worktree' | 'index')[];
  refsTouched(p: FileWriteParams): readonly never[];
  discardsWorktree(p: FileWriteParams): readonly { readonly path: string }[];
  discardsIgnored(p: FileWriteParams): boolean;
  preconditions(ctx: CommandContext, p: FileWriteParams): AsyncResult<readonly Warning[]>;
  execute(ctx: CommandContext, p: FileWriteParams): AsyncResult<WrittenFile>;
  undo(
    ctx: CommandContext,
    p: FileWriteParams,
    snap: RepoSnapshot,
    r: WrittenFile,
  ): AsyncResult<void>;
  redo(
    ctx: CommandContext,
    p: FileWriteParams,
    snap: RepoSnapshot,
    r: WrittenFile,
  ): AsyncResult<WrittenFile>;
}

function sameBytes(a: Uint8Array, b: Uint8Array): boolean {
  if (a.length !== b.length) return false;
  for (let i = 0; i < a.length; i++) if (a[i] !== b[i]) return false;
  return true;
}

/** The handler as the registry's generic type (the executor passes validated parameters). */
export function asCommandHandler(h: FileWriteImpl): CommandHandler {
  // `file.write` is not (yet) in the pipeline's closed `commandKinds`; the registry and the
  // executor key handlers by the kind string, so the handler registers under its own name.
  return h as unknown as CommandHandler;
}
