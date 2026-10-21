/** Remote configuration: `git remote add/remove/rename/set-url` and the configured list. */
import type { RepositoryInfo } from '@git-averse/domain';
import { err, ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';

import { engineError, text, type Refinement, type RemoteContext } from './internal/context.js';
import { checkRemoteName, checkUrl, displayUrl } from './internal/validate.js';
import type { Remote, RemoteAddOptions, RemoteSetUrlOptions } from './types.js';

/** Messages the shared classifier leaves generic for `git remote`. */
const remoteRules: readonly Refinement[] = [
  {
    id: 'remoteMissing',
    pattern: /^error: No such remote:|^fatal: No such remote/m,
    code: 'NotFound',
    fallback: 'The remote does not exist.',
  },
  {
    id: 'remoteExists',
    pattern: /^error: remote \S+ already exists\.|^fatal: remote \S+ already exists\./m,
    code: 'PreconditionFailed',
    fallback: 'A remote with this name already exists.',
    reason: 'alreadyExists',
  },
];

interface Accumulated {
  url: string | null;
  pushUrls: string[];
  fetch: string[];
}

/**
 * Parses `git config -z --get-regexp ^remote\.` output (`key\nvalue\0` records) into remotes
 * in first-appearance order. Keys are `remote.<name>.<var>`; `<name>` may contain dots.
 */
export function parseRemoteConfig(bytes: Uint8Array): Remote[] {
  const byName = new Map<string, Accumulated>();
  for (const record of text(bytes).split('\0')) {
    if (record === '') continue;
    const nl = record.indexOf('\n');
    const key = nl < 0 ? record : record.slice(0, nl);
    const value = nl < 0 ? '' : record.slice(nl + 1);
    if (!key.startsWith('remote.')) continue;
    const dot = key.lastIndexOf('.');
    if (dot <= 'remote.'.length) continue;
    const name = key.slice('remote.'.length, dot);
    const variable = key.slice(dot + 1).toLowerCase();
    let acc = byName.get(name);
    if (acc === undefined) {
      acc = { url: null, pushUrls: [], fetch: [] };
      byName.set(name, acc);
    }
    if (variable === 'url') acc.url ??= value;
    else if (variable === 'pushurl') acc.pushUrls.push(value);
    else if (variable === 'fetch') acc.fetch.push(value);
  }
  const out: Remote[] = [];
  for (const [name, acc] of byName) {
    // A section with only unrelated keys (e.g. `remote.x.prune`) is not a remote.
    if (acc.url === null && acc.pushUrls.length === 0) continue;
    const fetchUrl = acc.url === null ? null : displayUrl(acc.url);
    const pushUrls = acc.pushUrls.map(displayUrl);
    out.push({
      name,
      fetchUrl: fetchUrl?.url ?? null,
      pushUrls: pushUrls.map((p) => p.url),
      fetchRefspecs: acc.fetch,
      credentialsInUrl: (fetchUrl?.credentials ?? false) || pushUrls.some((p) => p.credentials),
    });
  }
  return out;
}

/** `git remote` configuration commands. */
export class RemotesCli {
  readonly #ctx: RemoteContext;

  constructor(ctx: RemoteContext) {
    this.#ctx = ctx;
  }

  async list(repo: RepositoryInfo, o?: CallOptions): AsyncResult<readonly Remote[]> {
    const r = await this.#ctx.run(
      this.#ctx
        .git(repo)
        .sub('config')
        .flag('-z')
        .flag('--get-regexp')
        .arg('^remote\\.')
        .readOnly()
        .expectExit(0, 1),
      o,
    );
    if (!r.ok) return r;
    return ok(r.value.exitCode === 1 ? [] : parseRemoteConfig(r.value.stdout));
  }

  async add(repo: RepositoryInfo, opts: RemoteAddOptions, o?: CallOptions): AsyncResult<Remote> {
    const name = checkRemoteName(opts.name);
    if (!name.ok) return name;
    const url = checkUrl(opts.url);
    if (!url.ok) return url;
    let b = this.#ctx.git(repo).sub('remote add');
    if (opts.noTags === true) b = b.flag('--no-tags');
    const r = await this.#ctx.exec(b.arg(name.value).arg(url.value), o, remoteRules);
    if (!r.ok) return r;
    return this.#find(repo, name.value, o);
  }

  async remove(repo: RepositoryInfo, name: string, o?: CallOptions): AsyncResult<void> {
    const n = checkRemoteName(name);
    if (!n.ok) return n;
    return this.#ctx.exec(this.#ctx.git(repo).sub('remote remove').arg(n.value), o, remoteRules);
  }

  async rename(
    repo: RepositoryInfo,
    from: string,
    to: string,
    o?: CallOptions,
  ): AsyncResult<Remote> {
    const a = checkRemoteName(from);
    if (!a.ok) return a;
    const b = checkRemoteName(to);
    if (!b.ok) return b;
    const r = await this.#ctx.exec(
      this.#ctx.git(repo).sub('remote rename').flag('--no-progress').arg(a.value).arg(b.value),
      o,
      remoteRules,
    );
    if (!r.ok) return r;
    return this.#find(repo, b.value, o);
  }

  async setUrl(
    repo: RepositoryInfo,
    name: string,
    url: string,
    opts: RemoteSetUrlOptions = {},
    o?: CallOptions,
  ): AsyncResult<Remote> {
    const n = checkRemoteName(name);
    if (!n.ok) return n;
    const u = checkUrl(url);
    if (!u.ok) return u;
    let b = this.#ctx.git(repo).sub('remote set-url');
    if (opts.push === true) b = b.flag('--push');
    const r = await this.#ctx.exec(b.arg(n.value).arg(u.value), o, remoteRules);
    if (!r.ok) return r;
    return this.#find(repo, n.value, o);
  }

  async #find(repo: RepositoryInfo, name: string, o?: CallOptions): AsyncResult<Remote> {
    const all = await this.list(repo, o);
    if (!all.ok) return all;
    return findRemote(all.value, name);
  }
}

function findRemote(all: readonly Remote[], name: string): Result<Remote> {
  const found = all.find((r) => r.name === name);
  if (found !== undefined) return ok(found);
  return err(
    engineError('NotFound', 'remoteMissing', 'The remote {name} does not exist.', undefined, {
      name,
    }),
  );
}
