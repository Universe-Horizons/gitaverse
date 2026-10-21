/**
 * Small fakes of the hosting tests: a scripted loopback listener, a deterministic random source
 * and an in-memory credential store. Obviously fake data only.
 */
import type {
  CredentialStorePort,
  GitCredential,
  LoopbackCallback,
  LoopbackListener,
  LoopbackListenerPort,
  LoopbackPage,
  SecureRandomPort,
} from '@git-averse/application';
import {
  AppError,
  abortReason,
  deferred,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Deferred,
} from '@git-averse/kernel';

/** Deterministic "random" bytes (a counter); never use outside tests. */
export class SequenceRandom implements SecureRandomPort {
  #n = 0;
  readonly requests: number[] = [];

  bytes(length: number): Uint8Array {
    this.requests.push(length);
    const out = new Uint8Array(length);
    for (let i = 0; i < length; i++) out[i] = (this.#n++ * 37 + 11) & 0xff;
    return out;
  }
}

/** A loopback listener whose requests the test delivers with `deliver(query)`. */
export class FakeLoopback implements LoopbackListenerPort {
  readonly listeners: FakeListener[] = [];
  failListen: AppError | undefined;
  port = 49152;

  listen(path: string, o?: CallOptions): AsyncResult<LoopbackListener> {
    if (o?.signal?.aborted === true) return Promise.resolve(err(abortReason(o.signal)));
    if (this.failListen !== undefined) return Promise.resolve(err(this.failListen));
    const l = new FakeListener(`http://127.0.0.1:${String(this.port++)}${path}`);
    this.listeners.push(l);
    return Promise.resolve(ok(l));
  }

  /** The most recent listener. */
  get last(): FakeListener {
    const l = this.listeners[this.listeners.length - 1];
    if (l === undefined) throw new Error('no listener yet');
    return l;
  }
}

function abortedNow(signal: AbortSignal | undefined): AppError | undefined {
  return signal?.aborted === true ? abortReason(signal) : undefined;
}

/** One scripted listener. */
export class FakeListener implements LoopbackListener {
  readonly redirectUri: string;
  released = false;
  readonly #queue: { query: Record<string, string>; page: Deferred<LoopbackPage> }[] = [];
  #waiter: Deferred<undefined> | undefined;

  constructor(redirectUri: string) {
    this.redirectUri = redirectUri;
  }

  /** Simulates the browser hitting the redirect URI; resolves with the page shown. */
  deliver(query: Record<string, string>): Promise<LoopbackPage> {
    const page = deferred<LoopbackPage>();
    this.#queue.push({ query, page });
    this.#waiter?.resolve(undefined);
    return page.promise;
  }

  async next(o?: CallOptions): AsyncResult<LoopbackCallback> {
    for (;;) {
      if (this.released) {
        return err(AppError.create({ code: 'Io', message: { key: 'x', fallback: 'closed' } }));
      }
      const item = this.#queue.shift();
      if (item !== undefined) {
        let answered = false;
        return ok({
          query: item.query,
          respond: (p: LoopbackPage) => {
            if (answered) return;
            answered = true;
            item.page.resolve(p);
          },
        });
      }
      const signal = o?.signal;
      if (signal?.aborted === true) return err(abortReason(signal));
      const w = deferred<undefined>();
      this.#waiter = w;
      const onAbort = (): void => {
        w.resolve(undefined);
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      await w.promise;
      signal?.removeEventListener('abort', onAbort);
      const after = abortedNow(signal);
      if (after !== undefined) return err(after);
    }
  }

  release(): void {
    this.released = true;
    this.#waiter?.resolve(undefined);
  }
}

/** A credential store keeping credentials per host and username (like M-26's session store). */
export class MemoryCredentialStore implements CredentialStorePort {
  readonly creds = new Map<string, GitCredential>();
  readonly ops: string[] = [];
  failApprove: AppError | undefined;
  failReject: AppError | undefined;
  failFill: AppError | undefined;

  fill(url: string): AsyncResult<GitCredential | null> {
    this.ops.push(`fill ${url}`);
    if (this.failFill !== undefined) return Promise.resolve(err(this.failFill));
    const m = /^https:\/\/(?:([^@/]+)@)?([^/]+)\//.exec(url);
    if (m === null) return Promise.resolve(ok(null));
    const user = m[1] === undefined ? undefined : decodeURIComponent(m[1]);
    for (const c of this.creds.values()) {
      if (c.host === m[2] && (user === undefined || c.username === user))
        return Promise.resolve(ok(c));
    }
    return Promise.resolve(ok(null));
  }

  approve(cred: GitCredential): AsyncResult<void> {
    this.ops.push(`approve ${cred.host} ${cred.username ?? ''}`);
    if (this.failApprove !== undefined) return Promise.resolve(err(this.failApprove));
    this.creds.set(`${cred.host}\n${cred.username ?? ''}`, cred);
    return Promise.resolve(ok(undefined));
  }

  reject(cred: GitCredential): AsyncResult<void> {
    this.ops.push(`reject ${cred.host} ${cred.username ?? ''}`);
    if (this.failReject !== undefined) return Promise.resolve(err(this.failReject));
    this.creds.delete(`${cred.host}\n${cred.username ?? ''}`);
    return Promise.resolve(ok(undefined));
  }

  forgetAll(): AsyncResult<void> {
    this.creds.clear();
    return Promise.resolve(ok(undefined));
  }
}
