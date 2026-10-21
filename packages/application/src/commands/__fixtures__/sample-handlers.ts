/**
 * Sample command handlers for the pipeline's tests. They use only engine ports (plus a file
 * system for worktree edits), so the same handlers run on the in-memory `FakeGit` and on real
 * repositories through the test CLI engine.
 */
import { z } from 'zod';

import {
  joinRepoPath,
  parseOid,
  parseRefName,
  parseRepoRelativePath,
  parseRevspec,
  type Oid,
  type RefName,
} from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type Result } from '@git-averse/kernel';
import type { FileSystemPort, Pathspec } from '@git-averse/ports';

import type { CommandContext, CommandHandler, CommandKind } from '../types.js';

function bad(code: 'PreconditionFailed' | 'NotFound', fallback: string): Result<never> {
  return err(AppError.create({ code, message: { key: `sample.${code}`, fallback } }));
}

const name = z.string().regex(/^[a-z][a-z0-9/-]*$/);
const files = z.record(z.string().nullable());

function ref(prefix: string, n: string): Result<RefName> {
  return parseRefName(`${prefix}${n}`);
}

async function headOid(ctx: CommandContext): AsyncResult<Oid | undefined> {
  const h = await ctx.engine.discovery.head(ctx.session.info, { signal: ctx.signal });
  return h.ok ? ok(h.value.oid) : h;
}

async function writeFiles(
  ctx: CommandContext,
  fs: FileSystemPort,
  edits: Readonly<Record<string, string | null>>,
): AsyncResult<readonly Pathspec[]> {
  const root = ctx.session.info.worktree;
  if (root === null) return bad('PreconditionFailed', 'bare');
  const specs: Pathspec[] = [];
  for (const [path, content] of Object.entries(edits)) {
    const rel = parseRepoRelativePath(path);
    if (!rel.ok) return rel;
    const abs = joinRepoPath(root, rel.value);
    if (content === null) {
      const r = await fs.remove(abs, { recursive: false });
      if (!r.ok) return r;
    } else {
      const dir = abs.slice(0, Math.max(abs.lastIndexOf('/'), abs.lastIndexOf('\\')));
      const m = await fs.mkdirp(dir);
      if (!m.ok) return m;
      const w = await fs.writeFileAtomic(abs, content);
      if (!w.ok) return w;
    }
    specs.push({ path });
  }
  return ok(specs);
}

async function refValue(ctx: CommandContext, r: RefName): AsyncResult<Oid | undefined> {
  const listed = await ctx.engine.refs.list(
    ctx.session.info,
    { patterns: [r] },
    { signal: ctx.signal },
  );
  if (!listed.ok) return listed;
  return ok(listed.value.find((x) => x.name === r)?.oid);
}

const none = (): AsyncResult<readonly []> => Promise.resolve(ok([]));

/** `commit`: writes `files`, stages them and commits the index on HEAD. */
export function commitHandler(fs: FileSystemPort): CommandHandler<CommandKind, Oid> {
  const schema = z.object({ message: z.string().min(1), files: files.default({}) });
  return {
    type: 'commit',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    allowDuringOperation: ['merge'],
    schema,
    describe: () => ({ key: 'sample.commit', fallback: 'Commit' }),
    touches: () => ['head', 'refs', 'index', 'worktree'],
    refsTouched: () => 'head',
    discardsWorktree: () => false,
    preconditions: none,
    async execute(ctx, raw) {
      const p = schema.parse(raw);
      const repo = ctx.session.info;
      const o = { signal: ctx.signal };
      const specs = await writeFiles(ctx, fs, p.files);
      if (!specs.ok) return specs;
      if (specs.value.length > 0) {
        const staged = await ctx.engine.workingTree.stage(repo, specs.value, o);
        if (!staged.ok) return staged;
      }
      const tree = await ctx.engine.refUpdate.writeTree(repo, {}, o);
      if (!tree.ok) return tree;
      const parent = await headOid(ctx);
      if (!parent.ok) return parent;
      const commit = await ctx.engine.refUpdate.commitTree(
        repo,
        tree.value,
        parent.value === undefined ? [] : [parent.value],
        `${p.message}\n`,
        o,
      );
      if (!commit.ok) return commit;
      const moved = await ctx.engine.refUpdate.update(
        repo,
        'HEAD',
        commit.value,
        parent.value ?? null,
        'sample: commit',
        o,
      );
      return moved.ok ? ok(commit.value) : moved;
    },
  };
}

/** `stage`: writes `files` and stages them. */
export function stageHandler(fs: FileSystemPort): CommandHandler {
  const schema = z.object({ files });
  return {
    type: 'stage',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema,
    describe: () => ({ key: 'sample.stage', fallback: 'Stage' }),
    touches: () => ['index', 'worktree'],
    refsTouched: () => [],
    discardsWorktree: () => false,
    preconditions: none,
    async execute(ctx, raw) {
      const p = schema.parse(raw);
      const specs = await writeFiles(ctx, fs, p.files);
      if (!specs.ok) return specs;
      if (specs.value.length === 0) return ok(undefined);
      return ctx.engine.workingTree.stage(ctx.session.info, specs.value, { signal: ctx.signal });
    },
  };
}

/** `branch.create` / `tag.create`: a ref at HEAD; `branch.delete` / `tag.delete`. */
export function refHandlers(): readonly CommandHandler[] {
  const schema = z.object({ name });
  const make = (
    type: CommandKind,
    prefix: string,
    action: 'create' | 'delete',
  ): CommandHandler => ({
    type,
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema,
    describe: (raw) => ({
      key: `sample.${type}`,
      fallback: `${type} ${schema.parse(raw).name}`,
    }),
    touches: () => ['refs'],
    refsTouched: (raw) => {
      const r = ref(prefix, schema.parse(raw).name);
      return r.ok ? [r.value] : [];
    },
    discardsWorktree: () => false,
    async preconditions(ctx, raw) {
      const r = ref(prefix, schema.parse(raw).name);
      if (!r.ok) return r;
      const current = await refValue(ctx, r.value);
      if (!current.ok) return current;
      if (action === 'create' && current.value !== undefined) {
        return bad('PreconditionFailed', 'exists');
      }
      if (action === 'delete' && current.value === undefined) return bad('NotFound', 'missing');
      if (action === 'delete') {
        const h = await ctx.engine.discovery.head(ctx.session.info, { signal: ctx.signal });
        if (!h.ok) return h;
        if (h.value.ref === r.value) return bad('PreconditionFailed', 'checked out');
      }
      return ok([]);
    },
    async execute(ctx, raw) {
      const r = ref(prefix, schema.parse(raw).name);
      if (!r.ok) return r;
      const repo = ctx.session.info;
      const o = { signal: ctx.signal };
      if (action === 'create') {
        const at = await headOid(ctx);
        if (!at.ok) return at;
        if (at.value === undefined) return bad('PreconditionFailed', 'unborn');
        return ctx.engine.refUpdate.update(repo, r.value, at.value, null, `sample: ${type}`, o);
      }
      const current = await refValue(ctx, r.value);
      if (!current.ok) return current;
      return ctx.engine.refUpdate.delete(repo, r.value, current.value, o);
    },
  });
  return [
    make('branch.create', 'refs/heads/', 'create'),
    make('branch.delete', 'refs/heads/', 'delete'),
    make('tag.create', 'refs/tags/', 'create'),
    make('tag.delete', 'refs/tags/', 'delete'),
  ];
}

/** `tag.move`: points a tag at HEAD, snapshotting every ref (`refsTouched: 'all'`). */
export function tagMoveHandler(): CommandHandler {
  const schema = z.object({ name, to: z.string().optional() });
  return {
    type: 'tag.move',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema,
    describe: () => ({ key: 'sample.tagMove', fallback: 'Move tag' }),
    touches: () => ['refs'],
    refsTouched: () => 'all',
    discardsWorktree: () => false,
    preconditions: none,
    async execute(ctx, raw) {
      const p = schema.parse(raw);
      const r = ref('refs/tags/', p.name);
      if (!r.ok) return r;
      let target: Oid | undefined;
      if (p.to === undefined) {
        const h = await headOid(ctx);
        if (!h.ok) return h;
        target = h.value;
      } else {
        const t = parseOid(p.to);
        if (!t.ok) return t;
        target = t.value;
      }
      if (target === undefined) return bad('PreconditionFailed', 'unborn');
      return ctx.engine.refUpdate.update(
        ctx.session.info,
        r.value,
        target,
        undefined,
        'sample: move',
        {
          signal: ctx.signal,
        },
      );
    },
  };
}

/** `reset`: moves HEAD's branch `steps` first parents back (`soft`, `mixed` or `hard`). */
export function resetHandler(): CommandHandler {
  const schema = z.object({
    mode: z.enum(['soft', 'mixed', 'hard']),
    steps: z.number().int().min(0),
  });
  return {
    type: 'reset',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema,
    describe: () => ({ key: 'sample.reset', fallback: 'Reset' }),
    touches: (raw) =>
      schema.parse(raw).mode === 'hard'
        ? ['head', 'refs', 'index', 'worktree']
        : ['head', 'refs', 'index'],
    refsTouched: () => 'head',
    discardsWorktree: (raw) => (schema.parse(raw).mode === 'hard' ? [{ path: '.' }] : false),
    preconditions: none,
    async execute(ctx, raw) {
      const p = schema.parse(raw);
      const repo = ctx.session.info;
      const o = { signal: ctx.signal };
      const h = await headOid(ctx);
      if (!h.ok) return h;
      let at = h.value;
      for (let i = 0; i < p.steps && at !== undefined; i++) {
        const c = await ctx.engine.log.commit(repo, at, o);
        if (!c.ok) return c;
        at = c.value.parents[0];
      }
      if (at === undefined) return bad('PreconditionFailed', 'not enough history');
      const rev = parseRevspec(at);
      if (!rev.ok) return rev;
      return ctx.engine.reset.reset(repo, { target: rev.value, mode: p.mode }, o);
    },
  };
}

/** `discard`: drops worktree changes of `paths` (tracked: from the index; untracked: deleted). */
export function discardHandler(fs: FileSystemPort): CommandHandler {
  const schema = z.object({
    paths: z.array(z.string().min(1)).min(1),
    ignored: z.boolean().default(false),
  });
  return {
    type: 'discard',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema,
    describe: () => ({ key: 'sample.discard', fallback: 'Discard' }),
    touches: () => ['worktree'],
    refsTouched: () => [],
    discardsWorktree: (raw) => schema.parse(raw).paths.map((path) => ({ path })),
    discardsIgnored: (raw) => schema.parse(raw).ignored,
    preconditions: none,
    async execute(ctx, raw) {
      const p = schema.parse(raw);
      const repo = ctx.session.info;
      const root = repo.worktree;
      if (root === null) return bad('PreconditionFailed', 'bare');
      const o = { signal: ctx.signal };
      const specs = p.paths.map((path) => ({ path }));
      const st = await ctx.engine.status.status(
        repo,
        { untracked: 'all', ignored: p.ignored, paths: specs },
        o,
      );
      if (!st.ok) return st;
      const tracked: Pathspec[] = [];
      for (const e of st.value.entries) {
        if (e.index === '?' || e.index === '!') {
          const r = await fs.remove(joinRepoPath(root, e.path), { recursive: false });
          if (!r.ok) return r;
        } else if (e.worktree !== '.') {
          tracked.push({ path: e.path });
        }
      }
      if (tracked.length === 0) return ok(undefined);
      return ctx.engine.workingTree.discard(repo, tracked, { staged: false, worktree: true }, o);
    },
  };
}

/** Every sample handler. */
export function sampleHandlers(fs: FileSystemPort): readonly CommandHandler[] {
  return [
    commitHandler(fs),
    stageHandler(fs),
    ...refHandlers(),
    tagMoveHandler(),
    resetHandler(),
    discardHandler(fs),
  ];
}
