/**
 * `CredentialRequestFlow`: turns askpass prompts of running git commands into
 * `credential.requested` events and waits, bounded in time, for the host's `respond(...)`
 * (Observer; F-080, F-081 passphrases and host keys).
 */
import {
  EventBus,
  err,
  ok,
  onAbort,
  type AsyncResult,
  type CallOptions,
  type Logger,
  type Release,
  type Result,
  type Secret,
} from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import { remoteError, remoteFail } from './internal/support.js';
import type { AskpassHandler, AskpassKind, AskpassRequest, CredentialStorePort } from './ports.js';

/** A prompt waiting for the host's answer (plain data; texts are redacted by the bridge). */
export interface CredentialRequestEvent {
  readonly requestId: string;
  readonly kind: AskpassKind;
  /** The prompt as git or ssh printed it (redacted). */
  readonly prompt: string;
  readonly url?: string;
  readonly host?: string;
  readonly username?: string;
  readonly keyPath?: string;
  /** What asked: `fetch`, `pull`, `push`, `clone`, `lsRemote`, ... */
  readonly operation: string;
  /** The repository, when the operation runs in one. */
  readonly repoId?: string;
  /** `ClockPort.now()` after which the prompt is declined. */
  readonly expiresAt: number;
}

/**
 * An answer to a prompt:
 * - user name / password / passphrase / other prompts: `{ username?, password?, remember? }`
 *   (answering the user-name prompt with both fields answers the following password prompt of
 *   the same host without asking again);
 * - host key confirmation: `{ accept }`.
 *
 * `remember: 'session'` keeps the answer in memory for later operations on the same host (or
 * key) until `forget*`, a failed authentication or `dispose()`; nothing is ever written to disk
 * here (git's credential helpers store approved credentials themselves).
 */
export type CredentialResponse =
  | {
      readonly username?: string;
      readonly password?: Secret;
      readonly remember?: 'session' | 'never';
    }
  | { readonly accept: boolean };

/** How a request ended. */
export type CredentialOutcome = 'answered' | 'declined' | 'timedOut' | 'cancelled';

/** Events of {@link CredentialRequestFlow.events}. */
export interface CredentialFlowEvents {
  'credential.requested': CredentialRequestEvent;
  'credential.resolved': { readonly requestId: string; readonly outcome: CredentialOutcome };
}

/** Dependencies of {@link CredentialRequestFlow}. */
export interface CredentialRequestFlowDeps {
  readonly clock: ClockPort;
  /** Erased by `forgetAll` (F-080 "Forget All Credentials"). */
  readonly store?: CredentialStorePort;
  /** How long a prompt waits for `respond` (default 2 minutes). */
  readonly timeoutMs?: number;
  /** Where throwing event listeners (defects) are reported. */
  readonly logger?: Logger;
}

/** Where a prompt comes from (attached to its event). */
export interface CredentialContext {
  readonly operation: string;
  readonly repoId?: string;
}

/** A handler bound to one operation, with the hooks the services call when it ends. */
export interface CredentialScope extends Release {
  readonly handler: AskpassHandler;
  /** The operation failed to authenticate: drop what this scope answered from the session cache. */
  authFailed(): void;
}

interface Pending {
  readonly event: CredentialRequestEvent;
  readonly settle: (r: CredentialResponse | null, outcome: CredentialOutcome) => void;
}

interface Cached {
  readonly username?: string;
  readonly password?: Secret;
}

/**
 * ssh's answer to a host-key confirmation. Not a secret: branded without `secret()`, which would
 * register "yes" and make redaction mask the word in every later log line and error.
 */
// Brand only (compile-time); the value is the literal ssh expects.
const hostKeyAccepted = 'yes' as Secret;

/**
 * A user name as askpass answers it. User names are not secrets (git prints them in URLs and
 * messages); registering them with `secret()` would make redaction mask, say, the owner part of
 * every `https://host/<user>/repo` URL from then on.
 */
function userName(name: string): Secret {
  // Brand only (compile-time); the value is passed to git unchanged.
  return name as Secret;
}

const defaultTimeoutMs = 120_000;
const maxUsernameLength = 1024;

/** Cache key of a prompt: host (and user name) for credentials, the key file for passphrases. */
function keyOf(r: AskpassRequest): string | undefined {
  if (r.kind === 'passphrase') return r.keyPath === undefined ? undefined : `key:${r.keyPath}`;
  if (r.kind === 'username' || r.kind === 'password') {
    return r.host === undefined ? undefined : `host:${r.host.toLowerCase()}`;
  }
  return undefined;
}

function isAccept(r: CredentialResponse): r is { readonly accept: boolean } {
  return 'accept' in r;
}

/**
 * Relays credential prompts to the host.
 *
 * - `scope(context)` gives the askpass handler for one operation (services pass it to
 *   `AskpassStarterPort.start`); each prompt emits `credential.requested` and waits for
 *   `respond(requestId, answer)`, at most `timeoutMs`, then declines (git fails with
 *   `AuthFailed`). The bridge's abort signal (operation cancelled) declines at once.
 * - Answers flagged `remember: 'session'` answer later prompts of the same host or key file.
 * - Secrets live only in memory, inside `Secret` values; events carry no secret.
 */
export class CredentialRequestFlow {
  /** `credential.requested` / `credential.resolved`. */
  readonly events = new EventBus<CredentialFlowEvents>();
  readonly #deps: CredentialRequestFlowDeps;
  readonly #pending = new Map<string, Pending>();
  readonly #session = new Map<string, Cached>();
  #seq = 0;
  #disposed = false;

  constructor(deps: CredentialRequestFlowDeps) {
    this.#deps = deps;
  }

  /** Prompts waiting for an answer, oldest first. */
  pending(): readonly CredentialRequestEvent[] {
    return [...this.#pending.values()].map((p) => p.event);
  }

  /** Hosts and key files with remembered answers (no secrets). */
  remembered(): readonly string[] {
    return [...this.#session.keys()].sort();
  }

  /**
   * Answers a pending prompt (`null` declines it).
   *
   * @returns Err with `NotFound` when the request is unknown, already answered or timed out;
   * `InvalidArgument` when the answer does not fit the prompt (the request stays pending).
   */
  respond(requestId: string, response: CredentialResponse | null): Result<void> {
    const p = this.#pending.get(requestId);
    if (p === undefined) {
      return remoteFail(
        'NotFound',
        'credential.unknownRequest',
        'This credential request is no longer waiting for an answer.',
        { requestId },
      );
    }
    if (response !== null) {
      const invalid = this.#validate(p.event.kind, response);
      if (invalid !== undefined) return err(invalid);
    }
    p.settle(response, response === null ? 'declined' : 'answered');
    return ok(undefined);
  }

  /** A handler for one operation; release it when the operation ends. */
  scope(context: CredentialContext): CredentialScope {
    const used = new Set<string>();
    const local = new Map<string, Cached>();
    let released = false;
    const handler: AskpassHandler = (request, o) => {
      if (released || this.#disposed) return Promise.resolve(ok(null));
      return this.#answer(request, context, o.signal, local, used);
    };
    return {
      handler,
      authFailed: () => {
        for (const k of used) this.#session.delete(k);
      },
      release: () => {
        released = true;
        local.clear();
      },
    };
  }

  /** Forgets remembered answers of `host` (or of every host and key when absent). */
  forgetSession(host?: string): void {
    if (host === undefined) {
      this.#session.clear();
      return;
    }
    this.#session.delete(`host:${host.toLowerCase()}`);
  }

  /**
   * Forgets everything: remembered answers here and, when a store is configured, every
   * credential it approved (`CredentialStorePort.forgetAll`).
   */
  async forgetAll(o?: CallOptions): AsyncResult<void> {
    this.#session.clear();
    if (this.#deps.store === undefined) return ok(undefined);
    return this.#deps.store.forgetAll(o);
  }

  /** Declines every pending prompt and forgets everything in memory. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    for (const p of [...this.#pending.values()]) p.settle(null, 'cancelled');
    this.#session.clear();
  }

  #validate(kind: AskpassKind, r: CredentialResponse): ReturnType<typeof remoteError> | undefined {
    const bad = (why: string) =>
      remoteError(
        'InvalidArgument',
        'credential.invalidAnswer',
        'This answer does not fit the prompt.',
        {
          kind,
          why,
        },
      );
    if (kind === 'hostKey') return isAccept(r) ? undefined : bad('expectedAccept');
    if (isAccept(r)) return bad('unexpectedAccept');
    if (r.username !== undefined) {
      // eslint-disable-next-line no-control-regex -- control characters are what is refused
      if (r.username.length > maxUsernameLength || /[\x00-\x1f\x7f]/.test(r.username)) {
        return bad('username');
      }
    }
    if (r.password !== undefined && /[\r\n\0]/.test(r.password)) return bad('password');
    if (kind === 'username' && r.username === undefined) return bad('missingUsername');
    if (kind !== 'username' && r.password === undefined) return bad('missingPassword');
    return undefined;
  }

  async #answer(
    request: AskpassRequest,
    context: CredentialContext,
    signal: AbortSignal,
    local: Map<string, Cached>,
    used: Set<string>,
  ): AsyncResult<Secret | null> {
    const key = keyOf(request);
    const cached = key === undefined ? undefined : (local.get(key) ?? this.#session.get(key));
    const fromCache = this.#fromCache(request, cached);
    if (fromCache !== undefined) {
      if (key !== undefined && this.#session.has(key)) used.add(key);
      return ok(fromCache);
    }
    const response = await this.#ask(request, context, signal);
    if (response === null) return ok(null);
    if (isAccept(response)) return ok(response.accept ? hostKeyAccepted : null);
    if (key !== undefined) {
      const entry: Cached = {
        ...(response.username === undefined ? {} : { username: response.username }),
        ...(response.password === undefined ? {} : { password: response.password }),
      };
      local.set(key, entry);
      if (response.remember === 'session') {
        this.#session.set(key, entry);
        used.add(key);
      }
    }
    if (request.kind === 'username') {
      return ok(response.username === undefined ? null : userName(response.username));
    }
    return ok(response.password ?? null);
  }

  #fromCache(request: AskpassRequest, cached: Cached | undefined): Secret | undefined {
    if (cached === undefined) return undefined;
    if (request.kind === 'username') {
      return cached.username === undefined ? undefined : userName(cached.username);
    }
    // A password prompt for another user than the remembered one must ask again.
    if (
      request.kind === 'password' &&
      request.username !== undefined &&
      cached.username !== undefined &&
      request.username !== cached.username
    ) {
      return undefined;
    }
    return cached.password;
  }

  #ask(
    request: AskpassRequest,
    context: CredentialContext,
    signal: AbortSignal,
  ): Promise<CredentialResponse | null> {
    const timeoutMs = this.#deps.timeoutMs ?? defaultTimeoutMs;
    this.#seq++;
    const requestId = `cred-${this.#deps.clock.now().toString(36)}-${this.#seq.toString(36)}`;
    const event: CredentialRequestEvent = {
      requestId,
      kind: request.kind,
      prompt: request.prompt,
      ...(request.url === undefined ? {} : { url: request.url }),
      ...(request.host === undefined ? {} : { host: request.host }),
      ...(request.username === undefined ? {} : { username: request.username }),
      ...(request.keyPath === undefined ? {} : { keyPath: request.keyPath }),
      operation: context.operation,
      ...(context.repoId === undefined ? {} : { repoId: context.repoId }),
      expiresAt: this.#deps.clock.now() + timeoutMs,
    };
    return new Promise<CredentialResponse | null>((resolve) => {
      let done = false;
      const releases: Release[] = [];
      const settle = (r: CredentialResponse | null, outcome: CredentialOutcome): void => {
        if (done) return;
        done = true;
        this.#pending.delete(requestId);
        for (const x of releases) x.release();
        resolve(r);
        this.#emit('credential.resolved', { requestId, outcome });
      };
      this.#pending.set(requestId, { event, settle });
      releases.push(
        this.#deps.clock.setTimeout(() => {
          settle(null, 'timedOut');
        }, timeoutMs),
      );
      releases.push(
        onAbort(signal, () => {
          settle(null, 'cancelled');
        }),
      );
      // An already-aborted signal settles synchronously above; then nobody is asked.
      if (this.#pending.has(requestId)) this.#emit('credential.requested', event);
    });
  }

  #emit<K extends keyof CredentialFlowEvents>(k: K, e: CredentialFlowEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch (listenerError: unknown) {
      // A throwing listener is a defect of the listener; the prompt still waits for `respond`
      // or the timeout, so nothing here depends on the listener having run.
      this.#deps.logger?.error('credential flow listener threw', {
        event: k,
        error: listenerError,
      });
    }
  }
}
