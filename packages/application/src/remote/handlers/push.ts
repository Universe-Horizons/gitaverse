/**
 * Push commands (F-076, F-077, F-078): `push` of one branch (with upstream creation and
 * `--force-with-lease`), `push.tags` and `push.delete`. They change the remote, which no local
 * undo can take back, so they are not undoable; cancellation kills git (`kill`).
 *
 * A rejection because the remote has commits we lack becomes `NonFastForward` with
 * `details.suggestion: 'forceWithLease'` and the lease value to use (`details.expect`, the
 * remote-tracking ref the user saw), so the host can offer a safe force push. The lease is
 * always explicit (`<ref>:<expect>`): a bare `--force-with-lease` would trust the tracking ref,
 * which a background auto-fetch keeps moving.
 */
import { z } from 'zod';

import { AppError, err, ok } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import {
  branchRefSchema,
  branchShortName,
  oid,
  oidSchema,
  readRefs,
  refNameSchema,
  remoteFail,
  remoteNameSchema,
} from '../internal/support.js';
import type { Lease, PushRefUpdate } from '../ports.js';
import type { PushParams } from '../types.js';

import { type RemoteHandler, type RemoteHandlerDeps } from './handler.js';
import { networkStep } from './network-step.js';

/** The remote-tracking ref of `remoteBranch` on `remote` (`refs/remotes/<remote>/<short>`). */
export function trackingRefOf(remote: string, remoteBranch: string): string {
  return `refs/remotes/${remote}/${branchShortName(remoteBranch)}`;
}

/** The current value of the remote-tracking ref of `p` (`null` when absent). */
async function trackingValue(ctx: CommandContext, p: Pick<PushParams, 'remote' | 'remoteBranch'>) {
  const name = trackingRefOf(p.remote, p.remoteBranch);
  const refs = await readRefs({ session: ctx.session, engine: ctx.engine, signal: ctx.signal }, [
    name,
  ]);
  if (!refs.ok) return refs;
  return ok(refs.value.get(name) ?? null);
}

const nonFastForwardRejections: ReadonlySet<string> = new Set(['nonFastForward', 'fetchFirst']);

function rejectedUpdates(e: AppError): readonly PushRefUpdate[] {
  const updates: unknown = e.details['updates'];
  if (!Array.isArray(updates)) return [];
  // `details.updates` is the engine's `PushRefUpdate[]` (M-25, deviation 5).
  return (updates as readonly PushRefUpdate[]).filter((u) => u.status === 'rejected');
}

/** Maps a non-fast-forward rejection to the lease suggestion (F-077). */
export function withLeaseSuggestion(
  e: AppError,
  p: Pick<PushParams, 'remote' | 'branch' | 'remoteBranch' | 'force'>,
  expect: string | null,
): AppError {
  const rejections = rejectedUpdates(e).map((u) => u.rejection);
  const nonFf =
    e.code === 'NonFastForward' ||
    rejections.some((r) => r !== undefined && nonFastForwardRejections.has(r));
  if (nonFf && p.force === false) {
    return AppError.create({
      code: 'NonFastForward',
      message: {
        key: 'remote.push.nonFastForward',
        fallback:
          'The remote branch has commits that you do not have. Pull first, or force push with lease.',
      },
      details: {
        ...e.details,
        suggestion: 'forceWithLease',
        remote: p.remote,
        branch: p.branch,
        remoteBranch: p.remoteBranch,
        expect: expect ?? '',
      },
      cause: e,
    });
  }
  if (e.code === 'StaleInfo') {
    return AppError.create({
      code: 'StaleInfo',
      message: {
        key: 'remote.push.staleLease',
        fallback:
          'The remote branch moved since you last fetched; fetch and review before forcing.',
      },
      details: {
        ...e.details,
        suggestion: 'fetch',
        remote: p.remote,
        remoteBranch: p.remoteBranch,
      },
      cause: e,
    });
  }
  return e;
}

const pushSchema = z.object({
  remote: remoteNameSchema,
  branch: branchRefSchema,
  remoteBranch: branchRefSchema,
  force: z.union([z.literal('lease'), z.literal(false)]).default(false),
  expect: oidSchema.nullable().optional(),
  setUpstream: z.boolean().default(false),
  followTags: z.boolean().default(false),
  noVerify: z.boolean().default(false),
});

const pushBase = {
  kind: 'network' as const,
  undoable: false,
  cancellable: 'kill' as const,
  // A push only reads the local repository; a stopped merge or rebase does not matter.
  allowDuringOperation: true,
  refsTouched: () => [],
  discardsWorktree: () => false as const,
  preconditions: () => Promise.resolve(ok([])),
};

/** The `push` handler (one branch). */
export function pushHandler(deps: RemoteHandlerDeps): RemoteHandler<'push'> {
  return {
    ...pushBase,
    type: 'push',
    schema: pushSchema,
    describe: (p) => ({
      key: p.force === 'lease' ? 'remote.cmd.forcePush' : 'remote.cmd.push',
      fallback:
        p.force === 'lease' ? 'Force push {branch} to {remote}' : 'Push {branch} to {remote}',
      params: { branch: branchShortName(p.branch), remote: p.remote },
    }),
    touches: (p) => (p.setUpstream ? ['refs', 'config'] : ['refs']),
    async preconditions(ctx, p) {
      const listed = await ctx.engine.refs.list(
        ctx.session.info,
        { patterns: [p.branch] },
        {
          signal: ctx.signal,
        },
      );
      if (!listed.ok) return listed;
      if (!listed.value.some((r) => r.name === p.branch)) {
        return remoteFail('NotFound', 'push.noBranch', 'The branch {branch} does not exist.', {
          branch: p.branch,
        });
      }
      return ok([]);
    },
    async execute(ctx, p) {
      const tracking = await trackingValue(ctx, p);
      if (!tracking.ok) return tracking;
      let expect: string | null = tracking.value;
      if (p.expect !== undefined) expect = p.expect;
      let lease: readonly Lease[] | undefined;
      if (p.force === 'lease') {
        if (expect === null) lease = [{ ref: p.remoteBranch, expect: null }];
        else {
          const parsed = oid(expect);
          if (!parsed.ok) return parsed;
          lease = [{ ref: p.remoteBranch, expect: parsed.value }];
        }
      }
      const pushed = await networkStep(deps, ctx, 'push', (o) =>
        deps.remote.push(
          ctx.session.info,
          {
            remote: p.remote,
            refspecs: [`${p.branch}:${p.remoteBranch}`],
            ...(lease === undefined ? {} : { forceWithLease: lease }),
            ...(p.setUpstream ? { setUpstream: true } : {}),
            ...(p.followTags ? { followTags: true } : {}),
            ...(p.noVerify ? { noVerify: true } : {}),
          },
          o,
        ),
      );
      if (!pushed.ok) return err(withLeaseSuggestion(pushed.error, p, tracking.value));
      return ok({
        remote: p.remote,
        branch: p.branch,
        remoteBranch: p.remoteBranch,
        updates: pushed.value.updates,
        forced: pushed.value.updates.some((u) => u.status === 'forced'),
        upstreamSet: p.setUpstream,
      });
    },
  };
}

/** The `push.tags` handler. */
export function pushTagsHandler(deps: RemoteHandlerDeps): RemoteHandler<'push.tags'> {
  return {
    ...pushBase,
    type: 'push.tags',
    schema: z.object({
      remote: remoteNameSchema,
      tags: z.union([
        z.literal('all'),
        z
          .array(
            refNameSchema.refine((s) => s.startsWith('refs/tags/'), 'a tag ref (refs/tags/...)'),
          )
          .min(1),
      ]),
    }),
    describe: (p) =>
      p.tags === 'all'
        ? {
            key: 'remote.cmd.pushAllTags',
            fallback: 'Push all tags to {remote}',
            params: { remote: p.remote },
          }
        : {
            key: 'remote.cmd.pushTags',
            fallback: 'Push {count} tag(s) to {remote}',
            params: { remote: p.remote, count: p.tags.length },
          },
    touches: () => ['refs'],
    async execute(ctx, p) {
      const pushed = await networkStep(deps, ctx, 'push', (o) =>
        deps.remote.push(
          ctx.session.info,
          p.tags === 'all'
            ? { remote: p.remote, refspecs: [], tags: true }
            : { remote: p.remote, refspecs: p.tags.map((t) => `${t}:${t}`) },
          o,
        ),
      );
      return pushed.ok ? ok({ remote: p.remote, updates: pushed.value.updates }) : pushed;
    },
  };
}

/** The `push.delete` handler: deletes branches or tags on the remote. */
export function pushDeleteHandler(deps: RemoteHandlerDeps): RemoteHandler<'push.delete'> {
  return {
    ...pushBase,
    type: 'push.delete',
    schema: z.object({
      remote: remoteNameSchema,
      refs: z
        .array(
          refNameSchema.refine(
            (s) => s.startsWith('refs/heads/') || s.startsWith('refs/tags/'),
            'a branch or tag ref',
          ),
        )
        .min(1),
    }),
    describe: (p) => ({
      key: 'remote.cmd.deleteRemoteRefs',
      fallback: 'Delete {refs} on {remote}',
      params: { remote: p.remote, refs: p.refs.join(', ') },
    }),
    touches: () => ['refs'],
    async execute(ctx, p) {
      const pushed = await networkStep(deps, ctx, 'push', (o) =>
        deps.remote.push(ctx.session.info, { remote: p.remote, refspecs: p.refs, delete: true }, o),
      );
      return pushed.ok ? ok({ remote: p.remote, updates: pushed.value.updates }) : pushed;
    },
  };
}
