/**
 * Remote management commands (F-079): `remote.add`, `remote.remove`, `remote.rename`,
 * `remote.setUrl`. Configuration writes (`queued-only`), undoable with compare-and-swap custom
 * steps; an undo that finds the state it would produce accepts it (idempotent).
 */
import { z } from 'zod';

import { parseRefName } from '@git-averse/domain';
import { REDACTED, ok, redact, type AsyncResult, type Result } from '@git-averse/kernel';

import type { CommandContext } from '../../commands/index.js';
import {
  oid,
  refName,
  remoteFail,
  remoteNameSchema,
  undoConflict,
  urlSchema,
} from '../internal/support.js';
import type { Remote, RemotePort } from '../ports.js';
import type {
  RemoteRemoveParams,
  RemoteRemoveResult,
  RemoteSetUrlParams,
  RemovedRef,
  RemovedUpstream,
} from '../types.js';

import { signalled, type RemoteHandler, type RemoteHandlerDeps } from './handler.js';

/** `scheme://user[:pass]@host`: a URL whose user part git (and our redaction) treat as secret. */
const userinfoUrl = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/[^/?#\s]*@/;

/** `r` with every URL passed through redaction (results are journaled). */
function safeRemote(r: Remote): Remote {
  const clean = (u: string): string => {
    const r = redact(u);
    return typeof r === 'string' ? r : REDACTED;
  };
  return {
    ...r,
    fetchUrl: r.fetchUrl === null ? null : clean(r.fetchUrl),
    pushUrls: r.pushUrls.map(clean),
  };
}

/** Whether `url` embeds userinfo (never journaled). */
export function hasUserinfo(url: string): boolean {
  return userinfoUrl.test(url);
}

/** The remote `name`, or `null`. */
export async function findRemote(
  remote: RemotePort,
  ctx: CommandContext,
  name: string,
): AsyncResult<Remote | null> {
  const listed = await remote.list(ctx.session.info, signalled(ctx));
  if (!listed.ok) return listed;
  const found = listed.value.find((r) => r.name === name);
  return ok(found === undefined ? null : safeRemote(found));
}

/** A port answer with its URLs redacted. */
function safe(r: Result<Remote>): Result<Remote> {
  return r.ok ? ok(safeRemote(r.value)) : r;
}

/** URLs given to git: no control characters, no leading `-`, no embedded credentials. */
const remoteUrlSchema = urlSchema.refine(
  (u) => !hasUserinfo(u),
  'credentials in URLs are never stored; git asks for them',
);

function notFound(name: string): Result<never> {
  return remoteFail('NotFound', 'remote.notFound', 'There is no remote named {name}.', { name });
}

function exists(name: string): Result<never> {
  return remoteFail(
    'PreconditionFailed',
    'remote.exists',
    'A remote named {name} already exists.',
    {
      name,
      reason: 'alreadyExists',
    },
  );
}

/**
 * The first local value of `remote.<name>.<variable>` (git's `set-url` replaces the first one),
 * or `null`. Section and variable names compare case-insensitively, the remote name exactly.
 */
async function firstRemoteValue(
  ctx: CommandContext,
  name: string,
  variable: 'url' | 'pushurl',
): AsyncResult<string | null> {
  const listed = await ctx.engine.config.list(ctx.session.info, signalled(ctx));
  if (!listed.ok) return listed;
  const prefix = 'remote.';
  for (const e of listed.value) {
    if (e.scope !== 'local' && e.scope !== 'worktree') continue;
    const k = e.key;
    if (k.slice(0, prefix.length).toLowerCase() !== prefix) continue;
    const dot = k.lastIndexOf('.');
    if (k.slice(prefix.length, dot) !== name) continue;
    if (k.slice(dot + 1).toLowerCase() === variable) return ok(e.value);
  }
  return ok(null);
}

const base = {
  kind: 'local' as const,
  undoable: true,
  cancellable: 'queued-only' as const,
  // Configuration only: harmless while a merge or rebase is stopped.
  allowDuringOperation: true,
  refsTouched: () => [],
  discardsWorktree: () => false as const,
};

/** `remote.add`. */
export function remoteAddHandler(deps: RemoteHandlerDeps): RemoteHandler<'remote.add'> {
  const { remote } = deps;
  return {
    ...base,
    type: 'remote.add',
    schema: z.object({
      name: remoteNameSchema,
      url: remoteUrlSchema,
      noTags: z.boolean().default(false),
    }),
    describe: (p) => ({
      key: 'remote.cmd.add',
      fallback: 'Add remote {name}',
      params: { name: p.name },
    }),
    touches: () => ['config'],
    async preconditions(ctx, p) {
      const found = await findRemote(remote, ctx, p.name);
      if (!found.ok) return found;
      return found.value === null ? ok([]) : exists(p.name);
    },
    execute: async (ctx, p) =>
      safe(
        await remote.add(
          ctx.session.info,
          { name: p.name, url: p.url, noTags: p.noTags },
          signalled(ctx),
        ),
      ),
    async undo(ctx, p, _snap, result) {
      const found = await findRemote(remote, ctx, p.name);
      if (!found.ok) return found;
      if (found.value === null) return ok(undefined);
      if (found.value.fetchUrl !== result.fetchUrl) return undoConflict('remote', { name: p.name });
      return remote.remove(ctx.session.info, p.name, signalled(ctx));
    },
    async redo(ctx, p, _snap, result) {
      const found = await findRemote(remote, ctx, p.name);
      if (!found.ok) return found;
      if (found.value !== null) {
        return found.value.fetchUrl === result.fetchUrl
          ? ok(found.value)
          : undoConflict('remote', { name: p.name });
      }
      return safe(
        await remote.add(
          ctx.session.info,
          { name: p.name, url: p.url, noTags: p.noTags },
          signalled(ctx),
        ),
      );
    },
  };
}

/** The default fetch refspec git writes for `remote add <name>`. */
function defaultRefspec(name: string): string {
  return `+refs/heads/*:refs/remotes/${name}/*`;
}

async function removeRemote(
  deps: RemoteHandlerDeps,
  ctx: CommandContext,
  p: RemoteRemoveParams,
): AsyncResult<RemoteRemoveResult> {
  const info = ctx.session.info;
  const found = await findRemote(deps.remote, ctx, p.name);
  if (!found.ok) return found;
  if (found.value === null) return notFound(p.name);
  const url = await firstRemoteValue(ctx, p.name, 'url');
  if (!url.ok) return url;
  const pushUrl = await firstRemoteValue(ctx, p.name, 'pushurl');
  if (!pushUrl.ok) return pushUrl;
  const tagopt = await ctx.engine.config.get(info, `remote.${p.name}.tagopt`, signalled(ctx));
  if (!tagopt.ok) return tagopt;
  const tracking = await ctx.engine.refs.list(
    info,
    { patterns: [`refs/remotes/${p.name}/`] },
    signalled(ctx),
  );
  if (!tracking.ok) return tracking;
  const refs: RemovedRef[] = tracking.value
    .filter(
      (r) =>
        r.name.startsWith(`refs/remotes/${p.name}/`) && r.name !== `refs/remotes/${p.name}/HEAD`,
    )
    .map((r) => ({ ref: r.name, oid: r.oid }));
  const branches = await ctx.engine.refs.list(info, { patterns: ['refs/heads/'] }, signalled(ctx));
  if (!branches.ok) return branches;
  const upstreams: RemovedUpstream[] = [];
  for (const b of branches.value) {
    if (b.upstreamRemote === p.name && b.upstream !== undefined) {
      upstreams.push({ branch: b.name, upstream: b.upstream });
    }
  }
  const removed = await deps.remote.remove(info, p.name, signalled(ctx));
  if (!removed.ok) return removed;
  const credentials =
    found.value.credentialsInUrl ||
    (url.value !== null && hasUserinfo(url.value)) ||
    (pushUrl.value !== null && hasUserinfo(pushUrl.value));
  return ok({
    remote: safeRemote(found.value),
    url: credentials ? null : url.value,
    ...(credentials || pushUrl.value === null ? {} : { pushUrl: pushUrl.value }),
    noTags: tagopt.value === '--no-tags',
    refs,
    upstreams,
  });
}

async function restoreRemote(
  deps: RemoteHandlerDeps,
  ctx: CommandContext,
  name: string,
  result: RemoteRemoveResult,
): AsyncResult<void> {
  const info = ctx.session.info;
  if (result.url === null) {
    return remoteFail(
      'PreconditionFailed',
      'undo.urlWithCredentials',
      'The remote URL contained credentials, which are never recorded; add the remote again by hand.',
      { name },
    );
  }
  const added = await deps.remote.add(info, { name, url: result.url, noTags: result.noTags });
  if (!added.ok) return added;
  const restore = async (): AsyncResult<void> => {
    // The configured value; the listed one is display text (redacted) and is only a fallback
    // for a push URL that is not in the repository's own configuration.
    const listed = result.remote.pushUrls[0];
    const push = result.pushUrl ?? (listed?.includes(REDACTED) === true ? undefined : listed);
    if (push !== undefined) {
      const set = await deps.remote.setUrl(info, name, push, { push: true });
      if (!set.ok) return set;
    }
    const refspec = result.remote.fetchRefspecs[0];
    if (refspec !== undefined && refspec !== defaultRefspec(name)) {
      const set = await ctx.engine.config.set(info, `remote.${name}.fetch`, refspec, 'local');
      if (!set.ok) return set;
    }
    for (const r of result.refs) {
      const ref = refName(r.ref);
      if (!ref.ok) return ref;
      const value = oid(r.oid);
      if (!value.ok) return value;
      const u = await ctx.engine.refUpdate.update(
        info,
        ref.value,
        value.value,
        null,
        'undo: remote remove',
      );
      if (!u.ok) return u;
    }
    for (const u of result.upstreams) {
      const branch = parseRefName(u.branch);
      const upstream = parseRefName(u.upstream);
      if (!branch.ok || !upstream.ok) continue;
      const exists = await ctx.engine.refs.list(info, { patterns: [u.branch] });
      if (!exists.ok) return exists;
      // A branch deleted since then has no upstream to restore.
      if (!exists.value.some((r) => r.name === u.branch)) continue;
      const set = await ctx.engine.branch.setUpstream(info, {
        branch: branch.value,
        upstream: upstream.value,
      });
      if (!set.ok) return set;
    }
    return ok(undefined);
  };
  const restored = await restore();
  if (!restored.ok) {
    const back = await deps.remote.remove(info, name);
    if (!back.ok) ctx.logger.error('remote restore rollback failed', { code: back.error.code });
  }
  return restored;
}

/** `remote.remove` (also deletes the remote-tracking refs; undo restores them). */
export function remoteRemoveHandler(deps: RemoteHandlerDeps): RemoteHandler<'remote.remove'> {
  return {
    ...base,
    type: 'remote.remove',
    schema: z.object({ name: remoteNameSchema }),
    describe: (p) => ({
      key: 'remote.cmd.remove',
      fallback: 'Remove remote {name}',
      params: { name: p.name },
    }),
    touches: () => ['config', 'refs'],
    async preconditions(ctx, p) {
      const found = await findRemote(deps.remote, ctx, p.name);
      if (!found.ok) return found;
      return found.value === null ? notFound(p.name) : ok([]);
    },
    execute: (ctx, p) => removeRemote(deps, ctx, p),
    async undo(ctx, p, _snap, result) {
      const found = await findRemote(deps.remote, ctx, p.name);
      if (!found.ok) return found;
      if (found.value !== null) {
        return found.value.fetchUrl === result.remote.fetchUrl
          ? ok(undefined)
          : undoConflict('remote', { name: p.name });
      }
      return restoreRemote(deps, ctx, p.name, result);
    },
    async redo(ctx, p, _snap, result) {
      const found = await findRemote(deps.remote, ctx, p.name);
      if (!found.ok) return found;
      if (found.value === null) return ok(result);
      if (found.value.fetchUrl !== result.remote.fetchUrl) {
        return undoConflict('remote', { name: p.name });
      }
      return removeRemote(deps, ctx, p);
    },
  };
}

/** `remote.rename` (git moves the remote-tracking refs and upstream configuration). */
export function remoteRenameHandler(deps: RemoteHandlerDeps): RemoteHandler<'remote.rename'> {
  const { remote } = deps;
  const move = async (
    ctx: CommandContext,
    from: string,
    to: string,
  ): AsyncResult<'moved' | 'already' | 'conflict'> => {
    const listed = await remote.list(ctx.session.info, signalled(ctx));
    if (!listed.ok) return listed;
    const hasFrom = listed.value.some((r) => r.name === from);
    const hasTo = listed.value.some((r) => r.name === to);
    if (!hasFrom && hasTo) return ok('already');
    if (!hasFrom || hasTo) return ok('conflict');
    const renamed = await remote.rename(ctx.session.info, from, to, signalled(ctx));
    return renamed.ok ? ok('moved') : renamed;
  };
  return {
    ...base,
    type: 'remote.rename',
    schema: z
      .object({ from: remoteNameSchema, to: remoteNameSchema })
      .refine((p) => p.from !== p.to, 'the new name must differ'),
    describe: (p) => ({
      key: 'remote.cmd.rename',
      fallback: 'Rename remote {from} to {to}',
      params: { from: p.from, to: p.to },
    }),
    touches: () => ['config', 'refs'],
    async preconditions(ctx, p) {
      const listed = await remote.list(ctx.session.info, signalled(ctx));
      if (!listed.ok) return listed;
      if (!listed.value.some((r) => r.name === p.from)) return notFound(p.from);
      if (listed.value.some((r) => r.name === p.to)) return exists(p.to);
      return ok([]);
    },
    execute: async (ctx, p) =>
      safe(await remote.rename(ctx.session.info, p.from, p.to, signalled(ctx))),
    async undo(ctx, p) {
      const r = await move(ctx, p.to, p.from);
      if (!r.ok) return r;
      return r.value === 'conflict' ? undoConflict('remote', { name: p.to }) : ok(undefined);
    },
    async redo(ctx, p, _snap, result) {
      const r = await move(ctx, p.from, p.to);
      if (!r.ok) return r;
      if (r.value === 'conflict') return undoConflict('remote', { name: p.from });
      const found = await findRemote(remote, ctx, p.to);
      if (!found.ok) return found;
      return ok(found.value ?? result);
    },
  };
}

/** `remote.setUrl` (fetch URL, or push URL with `push`). */
export function remoteSetUrlHandler(deps: RemoteHandlerDeps): RemoteHandler<'remote.setUrl'> {
  const { remote } = deps;
  const variable = (p: RemoteSetUrlParams): 'url' | 'pushurl' => (p.push ? 'pushurl' : 'url');
  const setTo = async (
    ctx: CommandContext,
    p: RemoteSetUrlParams,
    url: string | null,
  ): AsyncResult<void> => {
    if (url === null) {
      return ctx.engine.config.unset(ctx.session.info, `remote.${p.name}.${variable(p)}`, 'local');
    }
    const set = await remote.setUrl(
      ctx.session.info,
      p.name,
      url,
      { push: p.push },
      signalled(ctx),
    );
    return set.ok ? ok(undefined) : set;
  };
  return {
    ...base,
    type: 'remote.setUrl',
    schema: z.object({
      name: remoteNameSchema,
      url: remoteUrlSchema,
      push: z.boolean().default(false),
    }),
    describe: (p) => ({
      key: p.push ? 'remote.cmd.setPushUrl' : 'remote.cmd.setUrl',
      fallback: p.push ? 'Change the push URL of {name}' : 'Change the URL of {name}',
      params: { name: p.name },
    }),
    touches: () => ['config'],
    async preconditions(ctx, p) {
      const found = await findRemote(remote, ctx, p.name);
      if (!found.ok) return found;
      return found.value === null ? notFound(p.name) : ok([]);
    },
    async execute(ctx, p) {
      const previous = await firstRemoteValue(ctx, p.name, variable(p));
      if (!previous.ok) return previous;
      const set = await remote.setUrl(
        ctx.session.info,
        p.name,
        p.url,
        { push: p.push },
        signalled(ctx),
      );
      if (!set.ok) return set;
      const recordable = previous.value === null || !hasUserinfo(previous.value);
      return ok({
        remote: safeRemote(set.value),
        ...(recordable ? { previous: previous.value } : {}),
      });
    },
    async undo(ctx, p, _snap, result) {
      if (result.previous === undefined) {
        return remoteFail(
          'PreconditionFailed',
          'undo.urlWithCredentials',
          'The previous URL contained credentials, which are never recorded.',
          { name: p.name },
        );
      }
      const current = await firstRemoteValue(ctx, p.name, variable(p));
      if (!current.ok) return current;
      if (current.value === result.previous) return ok(undefined);
      if (current.value !== p.url) return undoConflict('url', { name: p.name });
      return setTo(ctx, p, result.previous);
    },
    async redo(ctx, p, _snap, result) {
      const current = await firstRemoteValue(ctx, p.name, variable(p));
      if (!current.ok) return current;
      if (current.value !== p.url) {
        if (current.value !== (result.previous ?? null))
          return undoConflict('url', { name: p.name });
        const set = await setTo(ctx, p, p.url);
        if (!set.ok) return set;
      }
      const found = await findRemote(remote, ctx, p.name);
      if (!found.ok) return found;
      return ok({ ...result, remote: found.value ?? result.remote });
    },
  };
}
