/** `git ls-remote --symref`: the refs a remote advertises. */
import { parseOid, type Oid, type RepositoryInfo } from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult, type Result } from '@git-averse/kernel';

import { text, type RemoteContext } from './internal/context.js';
import { runNetwork } from './internal/network.js';
import { checkRemoteOrUrl, checkRemoteRef, invalid } from './internal/validate.js';
import type { LsRemoteOptions, LsRemoteResult, RemoteRef } from './types.js';

function parseError(line: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: { key: 'error.remote.lsRemoteLine', fallback: 'Unexpected ls-remote output.' },
    details: { line: line.slice(0, 200) },
  });
}

/**
 * Parses `ls-remote --symref` output: `<oid>\t<ref>`, `<oid>\t<tag>^{}` (peeled value of the
 * preceding annotated tag) and `ref: <target>\t<name>` (symbolic refs, before their value).
 *
 * @returns Err with ParseError on a malformed line.
 */
export function parseLsRemote(bytes: Uint8Array): Result<LsRemoteResult> {
  const refs: RemoteRef[] = [];
  const index = new Map<string, number>();
  const symrefs = new Map<string, string>();
  for (const raw of text(bytes).split('\n')) {
    const line = raw.endsWith('\r') ? raw.slice(0, -1) : raw;
    if (line === '') continue;
    const tab = line.indexOf('\t');
    if (tab <= 0 || tab === line.length - 1) return err(parseError(line));
    const left = line.slice(0, tab);
    const name = line.slice(tab + 1);
    if (left.startsWith('ref: ')) {
      symrefs.set(name, left.slice('ref: '.length));
      continue;
    }
    const oid = parseOid(left);
    if (!oid.ok) return err(parseError(line));
    if (name.endsWith('^{}')) {
      const base = name.slice(0, -3);
      const at = index.get(base);
      const prev = at === undefined ? undefined : refs[at];
      if (at === undefined || prev === undefined) return err(parseError(line));
      refs[at] = { ...prev, peeled: oid.value };
      continue;
    }
    const target = symrefs.get(name);
    index.set(name, refs.length);
    refs.push(
      target === undefined ? { name, oid: oid.value } : withSymref(name, oid.value, target),
    );
  }
  const head = symrefs.get('HEAD') ?? null;
  return ok({ refs, head });
}

function withSymref(name: string, oid: Oid, symref: string): RemoteRef {
  return { name, oid, symref };
}

/** `git ls-remote` (network; no progress). */
export async function lsRemote(
  ctx: RemoteContext,
  repo: RepositoryInfo | null,
  remoteOrUrl: string,
  o?: LsRemoteOptions,
): AsyncResult<LsRemoteResult> {
  const target = checkRemoteOrUrl(remoteOrUrl);
  if (!target.ok) return target;
  if (repo === null && !/[:/\\]/.test(target.value)) {
    return err(invalid('remoteNeedsRepo', 'A remote name needs a repository; pass a URL instead.'));
  }
  let b = ctx.git(repo).sub('ls-remote').flag('--symref');
  if (o?.heads === true) b = b.flag('--heads');
  if (o?.tags === true) b = b.flag('--tags');
  b = b.arg(target.value);
  for (const p of o?.patterns ?? []) {
    const ref = checkRemoteRef(p, true);
    if (!ref.ok) return ref;
    b = b.arg(ref.value);
  }
  const r = await runNetwork(ctx, { builder: b, o });
  if (!r.ok) return r;
  return parseLsRemote(r.value.stdout);
}
