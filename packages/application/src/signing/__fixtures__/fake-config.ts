/** In-memory `ConfigPort` and session stubs for the signing unit tests. */
import {
  unsafeRepoId,
  unsafeRepoPath,
  type ConfigEntry,
  type RepositoryInfo,
} from '@git-averse/domain';
import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';
import type { ConfigPort, ConfigScope, GitEngine } from '@git-averse/ports';

import type { SigningSession } from '../service.js';

type StoredScope = 'system' | 'global' | 'local' | 'worktree';
const order: readonly StoredScope[] = ['system', 'global', 'local', 'worktree'];

/** Keys are case-insensitive like git's (stored lower-case, as `--list` prints them). */
export class FakeConfig implements ConfigPort {
  readonly #data = new Map<StoredScope, Map<string, string[]>>();
  /** Every mutation, `set key=value@scope` / `unset key@scope`, in order. */
  readonly log: string[] = [];
  /** Fail the nth (1-based) `set`/`unset` from now with an `Io` error. */
  failMutation: number | undefined;
  failList = false;
  #mutations = 0;

  seed(scope: StoredScope, key: string, ...values: string[]): this {
    this.#bucket(scope).set(key.toLowerCase(), values);
    return this;
  }

  value(scope: StoredScope, key: string): string | null {
    const v = this.#data.get(scope)?.get(key.toLowerCase());
    return v === undefined || v.length === 0 ? null : (v[v.length - 1] ?? null);
  }

  #bucket(scope: StoredScope): Map<string, string[]> {
    let b = this.#data.get(scope);
    if (b === undefined) {
      b = new Map();
      this.#data.set(scope, b);
    }
    return b;
  }

  list(): AsyncResult<readonly ConfigEntry[]> {
    if (this.failList)
      return Promise.resolve(
        err(AppError.create({ code: 'Io', message: { key: 'x', fallback: 'list failed' } })),
      );
    const out: ConfigEntry[] = [];
    for (const scope of order) {
      for (const [key, values] of this.#data.get(scope) ?? []) {
        for (const value of values) out.push({ key, value, scope, origin: `file:/${scope}` });
      }
    }
    return Promise.resolve(ok(out));
  }

  async get(_repo: RepositoryInfo, key: string): AsyncResult<string | null> {
    const all = await this.list();
    if (!all.ok) return all;
    let found: string | null = null;
    for (const e of all.value) if (e.key === key.toLowerCase()) found = e.value;
    return ok(found);
  }

  #maybeFail(): AppError | undefined {
    this.#mutations++;
    if (this.failMutation !== undefined && this.#mutations === this.failMutation) {
      return AppError.create({ code: 'Io', message: { key: 'x', fallback: 'config locked' } });
    }
    return undefined;
  }

  set(_repo: RepositoryInfo, key: string, value: string, scope: ConfigScope): AsyncResult<void> {
    const failure = this.#maybeFail();
    if (failure !== undefined) return Promise.resolve(err(failure));
    this.log.push(`set ${key}=${value}@${scope}`);
    this.#bucket(scope).set(key.toLowerCase(), [value]);
    return Promise.resolve(ok(undefined));
  }

  unset(_repo: RepositoryInfo, key: string, scope: ConfigScope): AsyncResult<void> {
    const failure = this.#maybeFail();
    if (failure !== undefined) return Promise.resolve(err(failure));
    this.log.push(`unset ${key}@${scope}`);
    this.#bucket(scope).delete(key.toLowerCase());
    return Promise.resolve(ok(undefined));
  }
}

export const info: RepositoryInfo = {
  id: unsafeRepoId('repo-1'),
  worktree: unsafeRepoPath('/work/my repo'),
  gitDir: unsafeRepoPath('/work/my repo/.git'),
  commonDir: unsafeRepoPath('/work/my repo/.git'),
  isBare: false,
  isShallow: false,
  objectFormat: 'sha1',
};

/** A session stub: the service uses `info`, `engine.config` and `engine.commit`. */
export function sessionOf(engine: Partial<GitEngine>): SigningSession {
  // Only the members the signing service touches exist on the stub engine.
  return { info, engine: engine as GitEngine };
}
