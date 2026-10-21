/**
 * Branch commands (F-055, F-056): create, delete (several, local or remote-tracking), rename,
 * checkout with a policy for local changes (Strategy: refuse / autostash / force) and upstream.
 */
import { z } from 'zod';

import {
  parseOid,
  parseRefName,
  type HeadState,
  type Ref,
  type RefName,
  type Revspec,
} from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandContext, CommandHandler } from '../../commands/index.js';
import {
  branchRef,
  findRef,
  localFail,
  message,
  must,
  opts,
  readHead,
  refNameSchema,
  remoteRef,
  resolveCommit,
  rev,
  revSchema,
  undoConflict,
} from '../internal/support.js';
import {
  checkBackup,
  expectHead,
  expectRef,
  restoreIndex,
  restoreWorktree,
} from '../internal/undo.js';
import type {
  BranchCreateParams,
  BranchDeleteParams,
  CheckoutParams,
  CheckoutPolicy,
  CheckoutResult,
  DeletedBranch,
  SetUpstreamParams,
} from '../types.js';

import type { LocalHandler } from './handler.js';

const branchName = refNameSchema(branchRef);

/** Creating branches and setting upstreams is harmless during a merge or rebase. */
const anyOperation = true;

const createSchema = z.object({
  name: branchName,
  startPoint: revSchema.optional(),
  force: z.boolean().default(false),
  track: z.boolean().default(false),
});

async function upstreamOf(ctx: CommandContext, ref: RefName): AsyncResult<string | null> {
  const found = await findRef(ctx, ref);
  if (!found.ok) return found;
  return ok(found.value?.upstream ?? null);
}

async function setUpstream(
  ctx: CommandContext,
  branch: string,
  upstream: string | null,
): AsyncResult<void> {
  const b = parseRefName(branch);
  if (!b.ok) return b;
  const u = upstream === null ? null : parseRefName(upstream);
  if (u !== null && !u.ok) return u;
  return ctx.engine.branch.setUpstream(
    ctx.session.info,
    { branch: b.value, upstream: u === null ? null : u.value },
    opts(ctx),
  );
}

/** `branch.create` (F-055). Undo deletes it again (or moves it back after `force`). */
export const branchCreateHandler: LocalHandler<'branch.create'> = {
  type: 'branch.create',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: createSchema,
  describe: (p: BranchCreateParams) =>
    message('branch.create.describe', `Create branch ${p.name}`, { name: p.name }),
  touches: () => ['refs', 'config'],
  refsTouched: (p) => [must(branchRef(p.name))],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const ref = must(branchRef(p.name));
    const existing = await findRef(ctx, ref);
    if (!existing.ok) return existing;
    if (existing.value !== undefined && !p.force) {
      return localFail('PreconditionFailed', 'branch.exists', 'A branch with this name exists.', {
        name: ref,
      });
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const ref = must(branchRef(p.name));
    const before = await findRef(ctx, ref);
    if (!before.ok) return before;
    const created = await ctx.engine.branch.create(
      ctx.session.info,
      {
        name: ref,
        ...(p.startPoint === undefined ? {} : { startPoint: rev(p.startPoint) }),
        force: p.force,
        track: p.track,
      },
      opts(ctx),
    );
    if (!created.ok) return created;
    const upstream = p.track ? await upstreamOf(ctx, ref) : ok(null);
    if (!upstream.ok) return upstream;
    return ok({
      ref,
      oid: created.value.oid,
      ...(before.value === undefined ? {} : { previous: before.value.oid }),
      ...(upstream.value === null ? {} : { upstream: upstream.value }),
    });
  },
  async undo(ctx, _p, _snap, r) {
    const ref = await expectRef(ctx, r.ref, r.oid);
    if (!ref.ok) return ref;
    const repo = ctx.session.info;
    if (r.previous !== undefined) {
      const prev = parseOid(r.previous);
      const now = parseOid(r.oid);
      if (!prev.ok) return prev;
      if (!now.ok) return now;
      const u = await ctx.engine.refUpdate.update(
        repo,
        ref.value,
        prev.value,
        now.value,
        'git-averse: undo branch.create',
        opts(ctx),
      );
      return u.ok || u.error.code !== 'PreconditionFailed'
        ? u
        : undoConflict('ref', { ref: r.ref });
    }
    return ctx.engine.branch.delete(repo, { name: ref.value, force: true }, opts(ctx));
  },
  async redo(ctx, _p, _snap, r) {
    const ref = await expectRef(ctx, r.ref, r.previous ?? null);
    if (!ref.ok) return ref;
    const created = await ctx.engine.branch.create(
      ctx.session.info,
      { name: ref.value, startPoint: rev(r.oid), force: r.previous !== undefined },
      opts(ctx),
    );
    if (!created.ok) return created;
    if (r.upstream !== undefined) {
      const u = await setUpstream(ctx, r.ref, r.upstream);
      if (!u.ok) return u;
    }
    return ok(r);
  },
};

const deleteSchema = z
  .object({
    names: z.array(z.string().min(1).max(1024)).min(1).max(10_000),
    force: z.boolean().default(false),
    remote: z.boolean().default(false),
  })
  .refine(
    (p) => p.names.every((n) => (p.remote ? remoteRef(n) : branchRef(n)).ok),
    'valid branch names',
  );

function deleteRefs(p: BranchDeleteParams): RefName[] {
  return [...new Set(p.names.map((n) => must(p.remote ? remoteRef(n) : branchRef(n))))];
}

async function deleteOne(
  ctx: CommandContext,
  d: DeletedBranch,
  remote: boolean,
  force: boolean,
): AsyncResult<void> {
  const ref = parseRefName(d.ref);
  if (!ref.ok) return ref;
  if (!remote)
    return ctx.engine.branch.delete(ctx.session.info, { name: ref.value, force }, opts(ctx));
  const oid = parseOid(d.oid);
  if (!oid.ok) return oid;
  return ctx.engine.refUpdate.delete(ctx.session.info, ref.value, oid.value, opts(ctx));
}

/** The local (or remote-tracking) branches by full name, from one listing. */
async function refsUnder(ctx: CommandContext, remote: boolean): AsyncResult<Map<string, Ref>> {
  const listed = await ctx.engine.refs.list(
    ctx.session.info,
    { patterns: [remote ? 'refs/remotes/' : 'refs/heads/'] },
    opts(ctx),
  );
  if (!listed.ok) return listed;
  return ok(new Map(listed.value.map((r) => [r.name, r])));
}

/**
 * Re-creates deleted branches (newest deletion first) with their upstreams. `cancellable`
 * false: the rollback of a failed delete, which must run to the end.
 */
async function recreate(
  ctx: CommandContext,
  deleted: readonly DeletedBranch[],
  remote: boolean,
  cancellable: boolean,
): AsyncResult<void> {
  const o = cancellable ? opts(ctx) : {};
  for (const d of [...deleted].reverse()) {
    const ref = must(parseRefName(d.ref));
    const oid = parseOid(d.oid);
    if (!oid.ok) return oid;
    const c = await ctx.engine.refUpdate.update(
      ctx.session.info,
      ref,
      oid.value,
      null,
      'git-averse: undo branch.delete',
      o,
    );
    if (!c.ok)
      return c.error.code === 'PreconditionFailed' ? undoConflict('ref', { ref: d.ref }) : c;
    if (d.upstream !== undefined && !remote) {
      const b = parseRefName(d.ref);
      const u = parseRefName(d.upstream);
      if (!b.ok) return b;
      if (!u.ok) return u;
      const set = await ctx.engine.branch.setUpstream(
        ctx.session.info,
        { branch: b.value, upstream: u.value },
        o,
      );
      if (!set.ok) return set;
    }
  }
  return ok(undefined);
}

/**
 * `branch.delete` (F-055): several branches at once; with `remote`, remote-tracking refs (the
 * remote itself is not contacted; deleting on the remote is a 0.3 network command). Undo
 * re-creates each ref and its upstream.
 */
export const branchDeleteHandler: LocalHandler<'branch.delete'> = {
  type: 'branch.delete',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: deleteSchema,
  describe: (p) =>
    p.names.length === 1
      ? message('branch.delete.describe', `Delete branch ${p.names[0] ?? ''}`, {
          name: p.names[0] ?? '',
        })
      : message('branch.delete.describeMany', `Delete ${String(p.names.length)} branches`, {
          count: p.names.length,
        }),
  touches: () => ['refs', 'config'],
  refsTouched: (p) => deleteRefs(p),
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const head = await readHead(ctx);
    if (!head.ok) return head;
    const refs = await refsUnder(ctx, p.remote);
    if (!refs.ok) return refs;
    for (const ref of deleteRefs(p)) {
      if (!refs.value.has(ref)) {
        return localFail('NotFound', 'branch.missing', 'No such branch.', { name: ref });
      }
      if (head.value.ref === ref) {
        return localFail('PreconditionFailed', 'branch.checkedOut', 'The branch is checked out.', {
          name: ref,
        });
      }
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const refs = await refsUnder(ctx, p.remote);
    if (!refs.ok) return refs;
    const deleted: DeletedBranch[] = [];
    for (const ref of deleteRefs(p)) {
      const found = refs.value.get(ref);
      if (found === undefined) continue;
      const d: DeletedBranch = {
        ref,
        oid: found.oid,
        ...(found.upstream === undefined ? {} : { upstream: found.upstream }),
      };
      const r = await deleteOne(ctx, d, p.remote, p.force);
      if (!r.ok) {
        // A failed command is not journaled: put back what this run already deleted.
        await recreate(ctx, deleted, p.remote, false);
        return r;
      }
      deleted.push(d);
    }
    return ok({ deleted });
  },
  async undo(ctx, p, _snap, r) {
    for (const d of r.deleted) {
      const ref = await expectRef(ctx, d.ref, null);
      if (!ref.ok) return ref;
    }
    return recreate(ctx, r.deleted, p.remote, true);
  },
  async redo(ctx, p, _snap, r) {
    for (const d of r.deleted) {
      const ref = await expectRef(ctx, d.ref, d.oid);
      if (!ref.ok) return ref;
    }
    for (const d of r.deleted) {
      const x = await deleteOne(ctx, d, p.remote, true);
      if (!x.ok) return x;
    }
    return ok(r);
  },
};

const renameSchema = z.object({
  from: branchName,
  to: branchName,
  force: z.boolean().default(false),
});

/** `branch.rename` (F-055): the upstream and HEAD (when checked out) follow; undo renames back. */
export const branchRenameHandler: LocalHandler<'branch.rename'> = {
  type: 'branch.rename',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: renameSchema,
  describe: (p) =>
    message('branch.rename.describe', `Rename branch ${p.from} to ${p.to}`, {
      from: p.from,
      to: p.to,
    }),
  touches: () => ['refs', 'head', 'config'],
  refsTouched: (p) => [must(branchRef(p.from)), must(branchRef(p.to))],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const from = must(branchRef(p.from));
    const to = must(branchRef(p.to));
    if (from === to) {
      return localFail('InvalidArgument', 'branch.renameSame', 'The new name is the old name.');
    }
    const src = await findRef(ctx, from);
    if (!src.ok) return src;
    if (src.value === undefined)
      return localFail('NotFound', 'branch.missing', 'No such branch.', { name: from });
    const dst = await findRef(ctx, to);
    if (!dst.ok) return dst;
    if (dst.value !== undefined && !p.force) {
      return localFail('PreconditionFailed', 'branch.exists', 'A branch with this name exists.', {
        name: to,
      });
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const from = must(branchRef(p.from));
    const to = must(branchRef(p.to));
    const dst = await findRef(ctx, to);
    if (!dst.ok) return dst;
    const r = await ctx.engine.branch.rename(
      ctx.session.info,
      { from, to, force: p.force },
      opts(ctx),
    );
    if (!r.ok) return r;
    return ok({
      from,
      to,
      oid: r.value.oid,
      ...(dst.value === undefined ? {} : { replaced: dst.value.oid }),
    });
  },
  async undo(ctx, _p, _snap, r) {
    const to = await expectRef(ctx, r.to, r.oid);
    if (!to.ok) return to;
    const from = await expectRef(ctx, r.from, null);
    if (!from.ok) return from;
    const back = await ctx.engine.branch.rename(
      ctx.session.info,
      { from: to.value, to: from.value },
      opts(ctx),
    );
    if (!back.ok) return back;
    if (r.replaced === undefined) return ok(undefined);
    const old = parseOid(r.replaced);
    if (!old.ok) return old;
    return ctx.engine.refUpdate.update(
      ctx.session.info,
      to.value,
      old.value,
      null,
      'git-averse: undo branch.rename',
      opts(ctx),
    );
  },
  async redo(ctx, _p, _snap, r) {
    const from = await expectRef(ctx, r.from, r.oid);
    if (!from.ok) return from;
    const to = await expectRef(ctx, r.to, r.replaced ?? null);
    if (!to.ok) return to;
    const again = await ctx.engine.branch.rename(
      ctx.session.info,
      { from: from.value, to: to.value, force: r.replaced !== undefined },
      opts(ctx),
    );
    return again.ok ? ok(r) : again;
  },
};

const checkoutSchema = z.object({
  target: revSchema,
  policy: z.enum(['refuse', 'autostash', 'force']).default('refuse'),
  createBranch: branchName.optional(),
  detach: z.boolean().default(false),
});

/** Where a checkout goes: a local branch, or a commit (detached). */
type CheckoutTarget =
  | { readonly kind: 'branch'; readonly ref: RefName }
  | { readonly kind: 'commit'; readonly rev: Revspec };

async function resolveTarget(ctx: CommandContext, p: CheckoutParams): AsyncResult<CheckoutTarget> {
  if (!p.detach && p.createBranch === undefined) {
    const asBranch = branchRef(p.target);
    if (asBranch.ok) {
      const found = await findRef(ctx, asBranch.value);
      if (!found.ok) return found;
      if (found.value !== undefined) return ok({ kind: 'branch', ref: asBranch.value });
    }
  }
  const oid = await resolveCommit(ctx, p.target);
  if (!oid.ok) return oid;
  return ok({ kind: 'commit', rev: rev(oid.value) });
}

/** Paths with staged or unstaged changes of tracked files. */
async function trackedChanges(ctx: CommandContext): AsyncResult<number> {
  const st = await ctx.engine.status.status(ctx.session.info, { untracked: 'no' }, opts(ctx));
  if (!st.ok) return st;
  return ok(st.value.entries.filter((e) => e.index !== '?' && e.index !== '!').length);
}

/** The checkout itself, per policy (Strategy). */
async function switchTo(
  ctx: CommandContext,
  p: CheckoutParams,
  target: CheckoutTarget,
  policy: CheckoutPolicy,
): AsyncResult<HeadState> {
  const createBranch = p.createBranch === undefined ? undefined : must(branchRef(p.createBranch));
  return ctx.engine.branch.checkout(
    ctx.session.info,
    {
      target: target.kind === 'branch' ? target.ref : target.rev,
      ...(createBranch === undefined ? {} : { createBranch }),
      ...(target.kind === 'commit' && createBranch === undefined ? { detach: true } : {}),
      ...(policy === 'force' ? { force: true } : {}),
    },
    opts(ctx),
  );
}

function checkoutResult(
  head: HeadState,
  created: RefName | undefined,
  stashLeft?: string,
): Result<CheckoutResult> {
  if (head.oid === undefined) {
    return localFail(
      'PreconditionFailed',
      'checkout.unborn',
      'The checked-out branch has no commits.',
    );
  }
  return ok({
    head: {
      kind: head.kind === 'detached' ? 'detached' : 'branch',
      ...(head.kind === 'detached' || head.ref === undefined ? {} : { ref: head.ref }),
      oid: head.oid,
    },
    ...(created === undefined ? {} : { created }),
    ...(stashLeft === undefined ? {} : { stashLeft }),
  });
}

/** `autostash`: stash, switch, re-apply; a failed switch puts the changes back. */
async function checkoutAutostash(
  ctx: CommandContext,
  p: CheckoutParams,
  target: CheckoutTarget,
): AsyncResult<CheckoutResult> {
  const repo = ctx.session.info;
  const o = opts(ctx);
  const created = p.createBranch === undefined ? undefined : must(branchRef(p.createBranch));
  const stashed = await ctx.engine.stash.push(
    repo,
    { message: 'git-averse: autostash before checkout' },
    o,
  );
  if (!stashed.ok) return stashed;
  const switched = await switchTo(ctx, p, target, 'refuse');
  if (stashed.value === null) {
    return switched.ok ? checkoutResult(switched.value, created) : switched;
  }
  if (!switched.ok) {
    // Put the changes back where they were; the original error is what the caller needs.
    await ctx.engine.stash.pop(repo, 0, { reinstateIndex: true });
    return switched;
  }
  let popped = await ctx.engine.stash.pop(repo, 0, { reinstateIndex: true }, o);
  if (!popped.ok && popped.error.code !== 'Conflict') {
    popped = await ctx.engine.stash.pop(repo, 0, { reinstateIndex: false }, o);
  }
  if (!popped.ok && popped.error.code !== 'Conflict') return popped;
  return checkoutResult(switched.value, created, popped.ok ? undefined : stashed.value.oid);
}

/**
 * `branch.checkout` (F-056) with a policy for local changes: `refuse` (fail when tracked files
 * have changes), `autostash` (stash, switch, re-apply; a conflicting re-apply keeps the stash and
 * warns) or `force` (discard them; they are backed up for undo). Undo switches back, removes a
 * created branch and restores index and worktree from the snapshot.
 */
export const branchCheckoutHandler: LocalHandler<'branch.checkout'> = {
  type: 'branch.checkout',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  schema: checkoutSchema,
  describe: (p) =>
    p.createBranch === undefined
      ? message('branch.checkout.describe', `Check out ${p.target}`, { target: p.target })
      : message('branch.checkout.describeCreate', `Create and check out ${p.createBranch}`, {
          name: p.createBranch,
          target: p.target,
        }),
  touches: () => ['head', 'refs', 'index', 'worktree', 'stash'],
  refsTouched: (p) => (p.createBranch === undefined ? [] : [must(branchRef(p.createBranch))]),
  // Every policy can leave local changes behind or drop them; the backup keeps undo exact.
  discardsWorktree: () => [{ path: '.' }],
  async preconditions(ctx, p) {
    if (p.createBranch !== undefined) {
      const existing = await findRef(ctx, must(branchRef(p.createBranch)));
      if (!existing.ok) return existing;
      if (existing.value !== undefined) {
        return localFail('PreconditionFailed', 'branch.exists', 'A branch with this name exists.', {
          name: p.createBranch,
        });
      }
    }
    const target = await resolveTarget(ctx, p);
    if (!target.ok) return target;
    if (p.policy !== 'refuse') return ok([]);
    const dirty = await trackedChanges(ctx);
    if (!dirty.ok) return dirty;
    if (dirty.value > 0) {
      return localFail(
        'UnstagedChanges',
        'checkout.dirty',
        'There are local changes; stash or discard them first.',
        {
          count: dirty.value,
        },
      );
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const target = await resolveTarget(ctx, p);
    if (!target.ok) return target;
    const created = p.createBranch === undefined ? undefined : must(branchRef(p.createBranch));
    if (p.policy === 'autostash') {
      const r = await checkoutAutostash(ctx, p, target.value);
      if (r.ok && r.value.stashLeft !== undefined) {
        ctx.output({
          stream: 'stderr',
          text: 'The stashed changes conflict with the checked-out files; they stay in the stash.\n',
        });
      }
      return r;
    }
    const switched = await switchTo(ctx, p, target.value, p.policy);
    if (!switched.ok) return switched;
    return checkoutResult(switched.value, created);
  },
  async undo(ctx, _p, snap, r) {
    if (r.stashLeft !== undefined) {
      return localFail(
        'PreconditionFailed',
        'checkout.stashLeft',
        'Resolve or drop the autostash entry first.',
      );
    }
    if (snap.head.kind === 'unborn' || snap.head.oid === undefined) {
      return localFail(
        'Unsupported',
        'checkout.fromUnborn',
        'Cannot go back to a branch without commits.',
      );
    }
    const b = await checkBackup(snap);
    if (!b.ok) return b;
    const head = await expectHead(ctx, r.head);
    if (!head.ok) return head;
    if (r.created !== undefined) {
      const c = await expectRef(ctx, r.created, r.head.oid);
      if (!c.ok) return c;
    }
    const repo = ctx.session.info;
    const back = await ctx.engine.branch.checkout(
      repo,
      snap.head.kind === 'detached' || snap.head.ref === undefined
        ? { target: rev(snap.head.oid), detach: true }
        : { target: snap.head.ref },
      opts(ctx),
    );
    if (!back.ok) {
      return back.error.code === 'WouldOverwrite' ? undoConflict('worktree') : back;
    }
    if (r.created !== undefined) {
      const d = await ctx.engine.branch.delete(
        repo,
        { name: must(parseRefName(r.created)), force: true },
        opts(ctx),
      );
      if (!d.ok) return d;
    }
    const i = await restoreIndex(ctx, snap);
    if (!i.ok) return i;
    return restoreWorktree(ctx, snap, [{ path: '.' }]);
  },
};

const upstreamSchema = z.object({
  branch: branchName,
  upstream: z
    .string()
    .min(1)
    .max(1024)
    .refine((s) => remoteRef(s).ok || branchRef(s).ok, 'a branch name')
    .nullable(),
});

function upstreamRefOf(name: string): RefName {
  const remote = remoteRef(name);
  return remote.ok ? remote.value : must(branchRef(name));
}

async function expectUpstream(
  ctx: CommandContext,
  branch: RefName,
  want: string | null,
): AsyncResult<void> {
  const now = await upstreamOf(ctx, branch);
  if (!now.ok) return now;
  return now.value === want ? ok(undefined) : undoConflict('upstream', { branch });
}

async function changeUpstream(
  ctx: CommandContext,
  branch: RefName,
  from: string | null,
  to: string | null,
): AsyncResult<void> {
  if (from === to) return ok(undefined);
  return setUpstream(ctx, branch, to);
}

/** `branch.setUpstream`: set or unset the tracking branch; undo restores the previous one. */
export const branchSetUpstreamHandler: LocalHandler<'branch.setUpstream'> = {
  type: 'branch.setUpstream',
  kind: 'local',
  undoable: true,
  cancellable: 'queued-only',
  allowDuringOperation: anyOperation,
  schema: upstreamSchema,
  describe: (p: SetUpstreamParams) =>
    p.upstream === null
      ? message('branch.unsetUpstream.describe', `Stop tracking for ${p.branch}`, {
          branch: p.branch,
        })
      : message('branch.setUpstream.describe', `Track ${p.upstream} from ${p.branch}`, {
          branch: p.branch,
          upstream: p.upstream,
        }),
  touches: () => ['config', 'refs'],
  refsTouched: () => [],
  discardsWorktree: () => false,
  async preconditions(ctx, p) {
    const branch = await findRef(ctx, must(branchRef(p.branch)));
    if (!branch.ok) return branch;
    if (branch.value === undefined) {
      return localFail('NotFound', 'branch.missing', 'No such branch.', { name: p.branch });
    }
    if (p.upstream !== null) {
      const up = await findRef(ctx, upstreamRefOf(p.upstream));
      if (!up.ok) return up;
      if (up.value === undefined) {
        return localFail('NotFound', 'branch.upstreamMissing', 'No such upstream branch.', {
          name: p.upstream,
        });
      }
    }
    return ok([]);
  },
  async execute(ctx, p) {
    const branch = must(branchRef(p.branch));
    const previous = await upstreamOf(ctx, branch);
    if (!previous.ok) return previous;
    const upstream = p.upstream === null ? null : upstreamRefOf(p.upstream);
    const r = await changeUpstream(ctx, branch, previous.value, upstream);
    if (!r.ok) return r;
    return ok({ branch, previous: previous.value, upstream });
  },
  async undo(ctx, _p, _snap, r) {
    const branch = must(parseRefName(r.branch));
    const now = await expectUpstream(ctx, branch, r.upstream);
    if (!now.ok) return now;
    return changeUpstream(ctx, branch, r.upstream, r.previous);
  },
  async redo(ctx, _p, _snap, r) {
    const branch = must(parseRefName(r.branch));
    const now = await expectUpstream(ctx, branch, r.previous);
    if (!now.ok) return now;
    const c = await changeUpstream(ctx, branch, r.previous, r.upstream);
    return c.ok ? ok(r) : c;
  },
};

/** The branch handlers. */
export const branchHandlers: readonly CommandHandler[] = [
  branchCreateHandler,
  branchDeleteHandler,
  branchRenameHandler,
  branchCheckoutHandler,
  branchSetUpstreamHandler,
];
