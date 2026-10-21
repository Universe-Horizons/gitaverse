/**
 * `git push --progress --porcelain` with lease, upstream, tags and delete (F-076–F-078).
 *
 * Per-ref outcomes come from the porcelain table on stdout. When git rejected refs, the
 * rejected rows are rendered back into git's human table (` ! [rejected] a -> b (stale info)`)
 * and handed to the shared `StderrClassifier`, so a stale lease is `StaleInfo`, a
 * non-fast-forward `NonFastForward` and a declined hook `HookRejected`, exactly as for any other
 * git command.
 */
import { parseOid, type RepositoryInfo } from '@git-averse/domain';
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import { text, type RemoteContext } from './internal/context.js';
import type { LockScope } from './internal/locks.js';
import { runNetwork } from './internal/network.js';
import { startOperation } from './internal/operation.js';
import { checkRefspec, checkRemoteName, checkRemoteRef, invalid } from './internal/validate.js';
import type {
  NetworkOperation,
  NetworkOptions,
  PushOptions,
  PushRefStatus,
  PushRefUpdate,
  PushRejection,
  PushResult,
} from './types.js';

const flagStatus: Readonly<Record<string, PushRefStatus>> = {
  ' ': 'fastForward',
  '+': 'forced',
  '-': 'deleted',
  '*': 'created',
  '!': 'rejected',
  '=': 'upToDate',
};

const rejectionReasons: Readonly<Record<string, PushRejection>> = {
  'stale info': 'staleInfo',
  'non-fast-forward': 'nonFastForward',
  'fetch first': 'fetchFirst',
  'already exists': 'alreadyExists',
};

function rejectionOf(summary: string, reason: string | undefined): PushRejection {
  if (summary.startsWith('[remote ')) return 'remoteRejected';
  return (reason === undefined ? undefined : rejectionReasons[reason]) ?? 'other';
}

/**
 * Parses the porcelain table of `git push --porcelain` (`<flag>\t<from>:<to>\t<summary>`);
 * `To <url>` and `Done` lines and anything else are skipped.
 */
export function parsePushPorcelain(bytes: Uint8Array): PushRefUpdate[] {
  const out: PushRefUpdate[] = [];
  for (const raw of text(bytes).split('\n')) {
    const line = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
    const status = flagStatus[line.charAt(0)];
    if (status === undefined || line.charAt(1) !== '\t') continue;
    const rest = line.slice(2);
    const tab = rest.indexOf('\t');
    if (tab < 0) continue;
    const refs = rest.slice(0, tab);
    const summary = rest.slice(tab + 1);
    const colon = refs.indexOf(':');
    if (colon < 0) continue;
    const src = refs.slice(0, colon);
    const dst = refs.slice(colon + 1);
    const paren = /\(([^()]*)\)\s*$/.exec(summary);
    const reason = paren?.[1];
    const update: PushRefUpdate = {
      src: src === '' ? null : src,
      dst,
      status,
      summary,
      ...(reason === undefined ? {} : { reason }),
      ...(status === 'rejected' ? { rejection: rejectionOf(summary, reason) } : {}),
    };
    out.push(update);
  }
  return out;
}

/** git's human table row for a rejected update (what the classifier's patterns match). */
function humanRow(u: PushRefUpdate): string {
  const bracket = /^\[[^\]]*\]/.exec(u.summary)?.[0] ?? '[rejected]';
  const reason = u.reason === undefined ? '' : ` (${u.reason})`;
  return ` ! ${bracket} ${u.src ?? '(delete)'} -> ${u.dst}${reason}`;
}

function withDetails(e: AppError, extra: Readonly<Record<string, unknown>>): AppError {
  return AppError.create({
    code: e.code,
    message: e.message,
    retryable: e.retryable,
    details: { ...e.details, ...extra },
    ...(e.cause === undefined ? {} : { cause: e.cause }),
  });
}

/** Locks a push may leave locally: tracking refs and `config.lock` (`-u`). */
function pushLockScope(ctx: RemoteContext, repo: RepositoryInfo): LockScope {
  const p = ctx.path;
  return {
    files: [p.join(repo.commonDir, 'config.lock'), p.join(repo.commonDir, 'packed-refs.lock')],
    dirs: [p.join(repo.commonDir, 'refs', 'remotes')],
  };
}

/** `--force-with-lease` values; `null` is the bare flag (expect the tracking ref). */
function leaseArgs(lease: PushOptions['forceWithLease']): Result<readonly (string | null)[]> {
  if (lease === undefined || lease === false) return ok([]);
  if (lease === true) return ok([null]);
  const out: string[] = [];
  for (const l of lease) {
    const ref = checkRemoteRef(l.ref);
    if (!ref.ok) return ref;
    if (l.expect === undefined) {
      out.push(ref.value);
    } else if (l.expect === null) {
      out.push(`${ref.value}:`);
    } else {
      const oid = parseOid(l.expect);
      if (!oid.ok) return err(invalid('leaseOid', 'A lease must expect an object id.'));
      out.push(`${ref.value}:${oid.value}`);
    }
  }
  if (out.length === 0) return err(invalid('leaseEmpty', 'The list of leases is empty.'));
  return ok(out);
}

/** Starts `git push` (see `RemotePort.push`). */
export function push(
  ctx: RemoteContext,
  repo: RepositoryInfo,
  opts: PushOptions,
  o?: NetworkOptions,
): NetworkOperation<PushResult> {
  return startOperation(async (control) => {
    const remote = checkRemoteName(opts.remote);
    if (!remote.ok) return remote;
    const leases = leaseArgs(opts.forceWithLease);
    if (!leases.ok) return leases;
    if (opts.forceIfIncludes === true && leases.value.length === 0) {
      return err(invalid('includesNeedsLease', 'force-if-includes needs a lease.'));
    }
    if (opts.delete === true && (opts.refspecs.length === 0 || opts.tags === true)) {
      return err(invalid('deleteRefs', 'Name the remote refs to delete (and no --tags).'));
    }
    const specs: string[] = [];
    for (const s of opts.refspecs) {
      const spec = opts.delete === true ? checkRemoteRef(s) : checkRefspec(s);
      if (!spec.ok) return spec;
      specs.push(spec.value);
    }
    let b = ctx.git(repo).sub('push').progress().flag('--porcelain').expectExit(0, 1);
    for (const l of leases.value) {
      b = l === null ? b.flag('--force-with-lease') : b.opt('--force-with-lease', l);
    }
    if (opts.forceIfIncludes === true) b = b.flag('--force-if-includes');
    if (opts.setUpstream === true) b = b.flag('--set-upstream');
    if (opts.tags === true) b = b.flag('--tags');
    if (opts.followTags === true) b = b.flag('--follow-tags');
    if (opts.delete === true) b = b.flag('--delete');
    if (opts.atomic === true) b = b.flag('--atomic');
    if (opts.noVerify === true) b = b.flag('--no-verify');
    b = b.arg(remote.value);
    for (const s of specs) b = b.arg(s);

    const r = await runNetwork(ctx, {
      builder: b,
      o,
      control,
      lockScope: pushLockScope(ctx, repo),
    });
    if (!r.ok) return r;
    const updates = parsePushPorcelain(r.value.stdout);
    if (r.value.exitCode === 0) return ok({ updates });
    const rejected = updates.filter((u) => u.status === 'rejected');
    const stderr =
      rejected.length === 0
        ? r.value.stderr
        : `${r.value.stderr}\n${rejected.map(humanRow).join('\n')}\n`;
    const e = ctx.classifier.classify(
      r.value.cmd,
      r.value.exitCode,
      null,
      stderr,
      text(r.value.stdout),
    );
    return err(
      withDetails(e, {
        updates,
        rejected: rejected.map((u) => u.dst),
        partial: updates.some((u) => u.status !== 'rejected' && u.status !== 'upToDate'),
      }),
    );
  }, o?.signal);
}
