/**
 * Gitflow (F-069): `gitflow.init` (config + missing main/develop branches), `gitflow.start`
 * (prefixed branch from its base, checked out) and `gitflow.finish` (features and bugfixes:
 * merge `--no-ff` into develop; releases and hotfixes: into main, tag it, then merge the tag into
 * develop as git-flow AVH does; then delete the branch). Finishing is all-or-nothing: when a
 * step fails or stops on conflicts, every ref and HEAD go back to where they were and the error
 * (`Conflict` with the step and paths) is returned.
 */
import { z } from 'zod';

import { parseRefName, type RefName } from '@git-averse/domain';
import { err, ok, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import {
  gitflowBase,
  gitflowFinishTargets,
  gitflowKeys,
  gitflowTags,
  gitflowValues,
  readGitflowConfig,
} from '../internal/gitflow.js';
import { applyRefChanges, localRefs, refChanges, type RefMap } from '../internal/refs.js';
import {
  bornHead,
  branchRef,
  headRecord,
  message,
  messageSchema,
  needWorktree,
  opts,
  readHead,
  rev,
  revSchema,
  rewriteError,
  rewriteFail,
  shortRef,
  tagRef,
  undoConflict,
} from '../internal/support.js';
import type { RewritePorts } from '../ports.js';
import type {
  GitflowConfig,
  GitflowFinishParams,
  GitflowFinishResult,
  GitflowKind,
  RewriteHead,
  RewriteRefChange,
  RewriteHandler,
} from '../types.js';

import { portsFor, type RewriteHandlerDeps } from './common.js';

const prefixSchema = z
  .string()
  .max(200)
  .refine((s) => s === '' || parseRefName(`refs/heads/${s}x`).ok, 'a valid branch name prefix');

const branchNameSchema = z
  .string()
  .min(1)
  .max(200)
  .refine((s) => branchRef(s).ok, 'a valid branch name');

const configSchema = z.object({
  main: branchNameSchema,
  develop: branchNameSchema,
  prefixes: z.object({
    feature: prefixSchema,
    bugfix: prefixSchema,
    release: prefixSchema,
    hotfix: prefixSchema,
    support: prefixSchema,
  }),
  versionTagPrefix: z
    .string()
    .max(200)
    .refine((s) => s === '' || parseRefName(`refs/tags/${s}1`).ok, 'a valid tag prefix'),
});

const kindSchema = z.enum(['feature', 'bugfix', 'release', 'hotfix', 'support']);

const notInitialised = () =>
  rewriteFail(
    'PreconditionFailed',
    'gitflow.notInitialized',
    'Gitflow is not set up in this repository.',
  );

/**
 * The repository's gitflow configuration, checked like `gitflow.init` checks it: the values come
 * from git config (possibly edited by hand) and become revisions and ref names, so a value that
 * is not a valid branch name or prefix (`-x`, `a b`) is `PreconditionFailed`.
 */
async function config(ctx: CommandContext): AsyncResult<GitflowConfig> {
  const cfg = await readGitflowConfig(ctx.engine.config, ctx.session.info, opts(ctx));
  if (!cfg.ok) return cfg;
  if (cfg.value === null) return notInitialised();
  const checked = configSchema.safeParse(cfg.value);
  if (!checked.success) {
    return rewriteFail(
      'PreconditionFailed',
      'gitflow.invalidConfig',
      'The gitflow configuration holds an invalid branch name or prefix.',
      { issue: checked.error.issues[0]?.path.join('.') ?? '' },
    );
  }
  return ok(cfg.value);
}

/** The full ref of a gitflow branch (`feature/x` → `refs/heads/feature/x`). */
function flowBranch(cfg: GitflowConfig, kind: GitflowKind, name: string): Result<RefName> {
  return branchRef(`${cfg.prefixes[kind]}${name}`);
}

/** Local-scope values of the gitflow keys (`null` when unset there). */
async function localValues(ctx: CommandContext): AsyncResult<Record<string, string | null>> {
  const r = await ctx.engine.config.list(ctx.session.info, opts(ctx));
  if (!r.ok) return r;
  const out: Record<string, string | null> = {};
  for (const k of gitflowKeys()) out[k] = null;
  for (const e of r.value) {
    const key = e.key.toLowerCase();
    if (e.scope === 'local' && key in out) out[key] = e.value;
  }
  return ok(out);
}

async function writeValues(
  ctx: CommandContext,
  values: Readonly<Record<string, string | null>>,
): AsyncResult<void> {
  const repo = ctx.session.info;
  for (const [key, value] of Object.entries(values)) {
    const r =
      value === null
        ? await ctx.engine.config.unset(repo, key, 'local', opts(ctx))
        : await ctx.engine.config.set(repo, key, value, 'local', opts(ctx));
    if (!r.ok) return r;
  }
  return ok(undefined);
}

/** Branches `gitflow.init` creates: main at HEAD when missing, develop at main when missing. */
async function createBranches(
  ctx: CommandContext,
  cfg: GitflowConfig,
): AsyncResult<readonly RewriteRefChange[]> {
  const head = await bornHead(ctx);
  if (!head.ok) return head;
  const refs = await localRefs(ctx);
  if (!refs.ok) return refs;
  const main = branchRef(cfg.main);
  if (!main.ok) return main;
  const develop = branchRef(cfg.develop);
  if (!develop.ok) return develop;
  const created: RewriteRefChange[] = [];
  const mainOid = refs.value.get(main.value) ?? head.value.oid;
  if (!refs.value.has(main.value)) {
    created.push({ ref: main.value, before: null, after: mainOid });
  }
  if (!refs.value.has(develop.value) && develop.value !== main.value) {
    created.push({ ref: develop.value, before: null, after: mainOid });
  }
  const r = await applyRefChanges(ctx, created, 'redo', 'git-averse: gitflow init');
  return r.ok ? ok(created) : r;
}

/** The `gitflow.init` handler: writes the configuration and creates missing branches. */
export function gitflowInitHandler(): RewriteHandler<'gitflow.init'> {
  return {
    type: 'gitflow.init',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema: z.object({ config: configSchema }),
    describe: () => message('gitflow.init', 'Set up gitflow'),
    touches: () => ['config', 'refs'],
    refsTouched: () => 'all',
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const head = await bornHead(ctx);
      if (!head.ok) return head;
      if (p.config.main === p.config.develop) {
        return rewriteFail(
          'InvalidArgument',
          'gitflow.sameBranches',
          'Main and develop must differ.',
        );
      }
      return ok([]);
    },
    async execute(ctx, p) {
      const previous = await localValues(ctx);
      if (!previous.ok) return previous;
      const created = await createBranches(ctx, p.config);
      if (!created.ok) return created;
      const written = await writeValues(ctx, Object.fromEntries(gitflowValues(p.config)));
      if (!written.ok) {
        const back = await applyRefChanges(ctx, created.value, 'undo', 'git-averse: rollback');
        if (!back.ok) ctx.logger.warn('gitflow init rollback failed', { code: back.error.code });
        const restored = await writeValues(ctx, previous.value);
        if (!restored.ok)
          ctx.logger.warn('gitflow config rollback failed', { code: restored.error.code });
        return written;
      }
      return ok({ previous: previous.value, created: created.value });
    },
    async undo(ctx, _p, _snap, r) {
      const refs = await applyRefChanges(ctx, r.created, 'undo', 'git-averse: undo gitflow init');
      if (!refs.ok) return refs;
      return writeValues(ctx, r.previous);
    },
    async redo(ctx, p, _snap, r) {
      const refs = await applyRefChanges(ctx, r.created, 'redo', 'git-averse: redo gitflow init');
      if (!refs.ok) return refs;
      const written = await writeValues(ctx, Object.fromEntries(gitflowValues(p.config)));
      return written.ok ? ok(r) : written;
    },
  };
}

/** The `gitflow.start` handler: a prefixed branch from its base, checked out. */
export function gitflowStartHandler(): RewriteHandler<'gitflow.start'> {
  return {
    type: 'gitflow.start',
    kind: 'local',
    undoable: true,
    cancellable: 'queued-only',
    schema: z.object({
      kind: kindSchema,
      name: z.string().min(1).max(200),
      base: revSchema.refine((s) => !s.startsWith('-'), 'a revision').optional(),
    }),
    describe: (p) =>
      message('gitflow.start', `Start ${p.kind} ${p.name}`, { kind: p.kind, name: p.name }),
    touches: () => ['head', 'refs', 'index', 'worktree'],
    refsTouched: () => 'all',
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const cfg = await config(ctx);
      if (!cfg.ok) return cfg;
      const ref = flowBranch(cfg.value, p.kind, p.name);
      if (!ref.ok) return ref;
      const refs = await localRefs(ctx);
      if (!refs.ok) return refs;
      if (refs.value.has(ref.value)) {
        return rewriteFail('PreconditionFailed', 'gitflow.exists', 'The branch already exists.', {
          branch: ref.value,
        });
      }
      return ok([]);
    },
    async execute(ctx, p) {
      const cfg = await config(ctx);
      if (!cfg.ok) return cfg;
      const ref = flowBranch(cfg.value, p.kind, p.name);
      if (!ref.ok) return ref;
      const pre = await readHead(ctx);
      if (!pre.ok) return pre;
      const created = await ctx.engine.branch.create(
        ctx.session.info,
        {
          name: ref.value,
          startPoint: rev(p.base ?? gitflowBase(cfg.value, p.kind)),
          checkout: true,
        },
        opts(ctx),
      );
      if (!created.ok) return created;
      return ok({ branch: created.value.name, oid: created.value.oid, pre: headRecord(pre.value) });
    },
  };
}

/** Reads the current HEAD as a record. */
async function headNow(ctx: CommandContext): AsyncResult<RewriteHead> {
  const h = await readHead(ctx);
  return h.ok ? ok(headRecord(h.value)) : h;
}

/** Checks out a branch (or a detached commit) when HEAD is not there yet. */
async function checkout(ctx: CommandContext, rec: RewriteHead): AsyncResult<void> {
  const now = await headNow(ctx);
  if (!now.ok) return now;
  if (now.value.ref === rec.ref && (rec.ref !== null || now.value.oid === rec.oid)) {
    return ok(undefined);
  }
  const repo = ctx.session.info;
  if (rec.ref !== null) {
    const ref = parseRefName(rec.ref);
    if (!ref.ok) return ref;
    const r = await ctx.engine.branch.checkout(repo, { target: ref.value }, opts(ctx));
    return r.ok ? ok(undefined) : r;
  }
  if (rec.oid === null) return ok(undefined);
  const r = await ctx.engine.branch.checkout(
    repo,
    { target: rev(rec.oid), detach: true },
    opts(ctx),
  );
  return r.ok ? ok(undefined) : r;
}

/**
 * Puts refs and HEAD back to `pre` and `before`: re-creates `pre`'s branch if it was deleted,
 * checks it out, moves it back with `reset --keep`, then every other changed ref with
 * compare-and-swap.
 */
async function restore(
  ctx: CommandContext,
  pre: RewriteHead,
  changes: readonly RewriteRefChange[],
  reason: string,
): AsyncResult<void> {
  const own = changes.find((c) => c.ref === pre.ref);
  if (own?.after === null) {
    const r = await applyRefChanges(ctx, [own], 'undo', reason);
    if (!r.ok) return r;
  }
  const back = await checkout(ctx, pre);
  if (!back.ok) return back;
  if (own?.after != null && own.before !== null) {
    const r = await ctx.engine.reset.reset(
      ctx.session.info,
      { target: rev(own.before), mode: 'keep' },
      opts(ctx),
    );
    if (!r.ok) return r;
  }
  return applyRefChanges(
    ctx,
    changes.filter((c) => c.ref !== pre.ref),
    'undo',
    reason,
  );
}

/** Aborts what a failed step left in progress, then restores refs and HEAD (best effort). */
async function rollback(
  ctx: CommandContext,
  ports: RewritePorts,
  pre: RewriteHead,
  refsBefore: RefMap,
): Promise<void> {
  const state = await ctx.engine.discovery.operationState(ctx.session.info, opts(ctx));
  if (state.ok && state.value.kind !== 'none') {
    const aborted = await ports.sequencer.abort(ctx.session.info, opts(ctx));
    if (!aborted.ok)
      ctx.logger.warn('gitflow rollback: abort failed', { code: aborted.error.code });
  }
  const now = await localRefs(ctx);
  if (!now.ok) {
    ctx.logger.warn('gitflow rollback: refs unreadable', { code: now.error.code });
    return;
  }
  const r = await restore(ctx, pre, refChanges(refsBefore, now.value), 'git-averse: rollback');
  if (!r.ok) ctx.logger.warn('gitflow rollback failed', { code: r.error.code });
}

/** `Conflict` naming the step and the conflicted paths of a stopped merge or rebase. */
function stepConflict(step: string, paths: readonly string[]) {
  return rewriteError(
    'Conflict',
    'gitflow.conflict',
    'Finishing stopped on conflicts; nothing was changed. Merge by hand instead.',
    { step, paths: paths.join(',') },
  );
}

async function finish(
  ctx: CommandContext,
  ports: RewritePorts,
  cfg: GitflowConfig,
  p: GitflowFinishParams,
  branch: RefName,
): AsyncResult<{ readonly mergedInto: readonly string[]; readonly tag?: string }> {
  const repo = ctx.session.info;
  const o = opts(ctx);
  const targets = gitflowFinishTargets(cfg, p.kind);
  if (p.rebase && (p.kind === 'feature' || p.kind === 'bugfix')) {
    const develop = rev(cfg.develop);
    const r = await ports.rebase.start(
      repo,
      { upstream: develop, range: { from: develop, to: branch } },
      o,
    );
    if (!r.ok) return r;
    if (r.value.status === 'stopped') {
      return err(
        stepConflict(
          'rebase',
          r.value.conflicts.map((c) => c.path),
        ),
      );
    }
  }
  let tag: string | undefined;
  const merged: string[] = [];
  for (const [i, target] of targets.entries()) {
    const ref = branchRef(target);
    if (!ref.ok) return ref;
    const co = await ctx.engine.branch.checkout(repo, { target: ref.value }, o);
    if (!co.ok) return co;
    // Like git-flow AVH, the tag (not the branch) goes into develop once main is tagged, so
    // `git describe` on develop sees the release.
    const source = tag ?? branch;
    const what = tag === undefined ? 'branch' : 'tag';
    const m = await ports.merge.merge(
      repo,
      {
        source: rev(source),
        ff: 'no',
        message: `Merge ${what} '${shortRef(source)}' into ${target}`,
      },
      o,
    );
    if (!m.ok) return m;
    if (m.value.status === 'stopped') {
      return err(
        stepConflict(
          `merge:${target}`,
          m.value.conflicts.map((c) => c.path),
        ),
      );
    }
    merged.push(ref.value);
    if (i === 0 && gitflowTags(p.kind)) {
      const name = tagRef(`${cfg.versionTagPrefix}${p.name}`);
      if (!name.ok) return name;
      const t = await ctx.engine.tag.create(
        repo,
        {
          name: name.value,
          target: rev(ref.value),
          ...(p.tagMessage === undefined ? {} : { message: p.tagMessage }),
        },
        o,
      );
      if (!t.ok) return t;
      tag = name.value;
    }
  }
  if (!p.keepBranch) {
    const d = await ctx.engine.branch.delete(repo, { name: branch, force: true }, o);
    if (!d.ok) return d;
  }
  return ok({ mergedInto: merged, ...(tag === undefined ? {} : { tag }) });
}

/** The `gitflow.finish` handler (see the module comment). */
export function gitflowFinishHandler(deps: RewriteHandlerDeps): RewriteHandler<'gitflow.finish'> {
  return {
    type: 'gitflow.finish',
    kind: 'rewrite',
    undoable: true,
    cancellable: 'queued-only',
    schema: z.object({
      kind: z.enum(['feature', 'bugfix', 'release', 'hotfix']),
      name: z.string().min(1).max(200),
      tagMessage: messageSchema.optional(),
      keepBranch: z.boolean().default(false),
      rebase: z.boolean().default(false),
    }),
    describe: (p) =>
      message('gitflow.finish', `Finish ${p.kind} ${p.name}`, { kind: p.kind, name: p.name }),
    touches: () => ['head', 'refs', 'index', 'worktree', 'opState'],
    refsTouched: () => 'all',
    discardsWorktree: () => false,
    async preconditions(ctx, p) {
      const wt = needWorktree(ctx.session.info);
      if (!wt.ok) return wt;
      const cfg = await config(ctx);
      if (!cfg.ok) return cfg;
      const branch = flowBranch(cfg.value, p.kind, p.name);
      if (!branch.ok) return branch;
      const refs = await localRefs(ctx);
      if (!refs.ok) return refs;
      for (const name of [branch.value, ...gitflowFinishTargets(cfg.value, p.kind)]) {
        const ref = branchRef(name);
        if (!ref.ok) return ref;
        if (!refs.value.has(ref.value)) {
          return rewriteFail('NotFound', 'gitflow.noBranch', 'A gitflow branch does not exist.', {
            branch: ref.value,
          });
        }
      }
      if (gitflowTags(p.kind)) {
        const tag = tagRef(`${cfg.value.versionTagPrefix}${p.name}`);
        if (!tag.ok) return tag;
        if (refs.value.has(tag.value)) {
          return rewriteFail('PreconditionFailed', 'gitflow.tagExists', 'The version tag exists.', {
            tag: tag.value,
          });
        }
      }
      const st = await ctx.engine.status.status(ctx.session.info, { untracked: 'no' }, opts(ctx));
      if (!st.ok) return st;
      if (st.value.entries.length > 0) {
        return rewriteFail(
          'UnstagedChanges',
          'gitflow.dirty',
          'Commit or stash your changes before finishing.',
        );
      }
      return ok([]);
    },
    async execute(ctx, p) {
      const ports = portsFor(ctx, deps);
      if (!ports.ok) return ports;
      const cfg = await config(ctx);
      if (!cfg.ok) return cfg;
      const branch = flowBranch(cfg.value, p.kind, p.name);
      if (!branch.ok) return branch;
      const pre = await headNow(ctx);
      if (!pre.ok) return pre;
      const refsBefore = await localRefs(ctx);
      if (!refsBefore.ok) return refsBefore;
      const done = await finish(ctx, ports.value, cfg.value, p, branch.value);
      if (!done.ok) {
        // Also after a cancellation: a half-finished finish must not stay behind.
        await rollback(ctx, ports.value, pre.value, refsBefore.value);
        return done;
      }
      const post = await headNow(ctx);
      if (!post.ok) return post;
      const refsAfter = await localRefs(ctx);
      if (!refsAfter.ok) return refsAfter;
      const result: GitflowFinishResult = {
        branch: branch.value,
        mergedInto: done.value.mergedInto,
        ...(done.value.tag === undefined ? {} : { tag: done.value.tag }),
        pre: pre.value,
        post: post.value,
        refs: refChanges(refsBefore.value, refsAfter.value),
      };
      return ok(result);
    },
    async undo(ctx, _p, _snap, r) {
      const now = await headNow(ctx);
      if (!now.ok) return now;
      if (now.value.ref !== r.post.ref || now.value.oid !== r.post.oid) return undoConflict('head');
      const refs = await localRefs(ctx);
      if (!refs.ok) return refs;
      for (const c of r.refs) {
        if ((refs.value.get(c.ref) ?? null) !== c.after) return undoConflict('ref', { ref: c.ref });
      }
      return restore(ctx, r.pre, r.refs, 'git-averse: undo gitflow finish');
    },
    async redo(ctx, _p, _snap, r) {
      const now = await headNow(ctx);
      if (!now.ok) return now;
      if (now.value.ref !== r.pre.ref || now.value.oid !== r.pre.oid) return undoConflict('head');
      const refs = await localRefs(ctx);
      if (!refs.ok) return refs;
      for (const c of r.refs) {
        if ((refs.value.get(c.ref) ?? null) !== c.before)
          return undoConflict('ref', { ref: c.ref });
      }
      // Move every ref but the one HEAD ends on; then check that one out and move it with HEAD.
      const others = r.refs.filter((c) => c.ref !== r.post.ref && c.ref !== r.pre.ref);
      const moved = await applyRefChanges(ctx, others, 'redo', 'git-averse: redo gitflow finish');
      if (!moved.ok) return moved;
      const target = r.refs.find((c) => c.ref === r.post.ref);
      if (r.post.ref !== null && target !== undefined && target.before !== null) {
        const co = await checkout(ctx, { ref: r.post.ref, oid: target.before });
        if (!co.ok) return co;
        if (r.post.oid !== null) {
          const reset = await ctx.engine.reset.reset(
            ctx.session.info,
            { target: rev(r.post.oid), mode: 'keep' },
            opts(ctx),
          );
          if (!reset.ok) return reset;
        }
      } else {
        const co = await checkout(ctx, r.post);
        if (!co.ok) return co;
      }
      const own = r.refs.filter((c) => c.ref === r.pre.ref && c.ref !== r.post.ref);
      const last = await applyRefChanges(ctx, own, 'redo', 'git-averse: redo gitflow finish');
      return last.ok ? ok(r) : last;
    },
  };
}
