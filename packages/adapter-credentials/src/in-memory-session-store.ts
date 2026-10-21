/**
 * Credentials kept in process memory only, for the lifetime of the session.
 */
import { err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import { abortedErr, invalidApprove } from './abort.js';
import { credentialFromUrl, hostKey, validateCredential } from './protocol.js';
import type { CredentialStorePort, GitCredential } from './types.js';

/** Options of {@link InMemorySessionStore}. */
export interface InMemorySessionStoreOptions {
  /** Enables `passwordExpiryUtc`: an expired credential is not returned. */
  readonly clock?: Pick<ClockPort, 'now'>;
}

/**
 * A {@link CredentialStorePort} with the semantics git helpers have, minus persistence:
 * credentials are kept per `protocol://host` and username (the path is ignored, as with
 * `credential.useHttpPath=false`); `fill` returns the most recently approved one, or the one for
 * the username in the URL; `reject` erases the entries that agree with every attribute given.
 */
export class InMemorySessionStore implements CredentialStorePort {
  /** Insertion order is approval order; re-approving moves an entry to the end. */
  readonly #entries = new Map<string, GitCredential>();
  readonly #clock: Pick<ClockPort, 'now'> | undefined;

  constructor(opts: InMemorySessionStoreOptions = {}) {
    this.#clock = opts.clock;
  }

  /** Number of stored credentials (for tests and diagnostics; never exposes secrets). */
  get size(): number {
    return this.#entries.size;
  }

  fill(url: string, o?: CallOptions): AsyncResult<GitCredential | null> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return Promise.resolve(aborted);
    const wanted = credentialFromUrl(url);
    if (!wanted.ok) return Promise.resolve(wanted);
    const nowSeconds = this.#clock === undefined ? undefined : Math.floor(this.#clock.now() / 1000);
    let found: GitCredential | null = null;
    for (const [key, c] of this.#entries) {
      if (hostKey(c) !== hostKey(wanted.value)) continue;
      if (wanted.value.username !== undefined && c.username !== wanted.value.username) continue;
      if (
        nowSeconds !== undefined &&
        c.passwordExpiryUtc !== undefined &&
        c.passwordExpiryUtc <= nowSeconds
      ) {
        this.#entries.delete(key);
        continue;
      }
      found = c;
    }
    return Promise.resolve(ok(found));
  }

  approve(cred: GitCredential, o?: CallOptions): AsyncResult<void> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return Promise.resolve(aborted);
    const valid = validateCredential(cred);
    if (!valid.ok) return Promise.resolve(valid);
    if (cred.username === undefined || cred.password === undefined) {
      return Promise.resolve(err(invalidApprove()));
    }
    const key = `${hostKey(cred)}\n${cred.username}`;
    this.#entries.delete(key);
    this.#entries.set(key, cred);
    return Promise.resolve(ok(undefined));
  }

  reject(cred: GitCredential, o?: CallOptions): AsyncResult<void> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return Promise.resolve(aborted);
    const valid = validateCredential(cred);
    if (!valid.ok) return Promise.resolve(valid);
    for (const [key, c] of [...this.#entries]) {
      if (hostKey(c) !== hostKey(cred)) continue;
      if (cred.username !== undefined && c.username !== cred.username) continue;
      if (cred.password !== undefined && c.password !== cred.password) continue;
      this.#entries.delete(key);
    }
    return Promise.resolve(ok(undefined));
  }

  forgetAll(o?: CallOptions): AsyncResult<void> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return Promise.resolve(aborted);
    this.#entries.clear();
    return Promise.resolve(ok(undefined));
  }
}
