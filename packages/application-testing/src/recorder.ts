/**
 * Recording of session events and engine calls, in the order they happened.
 */
import type { RepoEventMap, RepoLockEvents } from '@git-averse/application';
import type { Release } from '@git-averse/kernel';
import type { GitEngine } from '@git-averse/ports';

/** One recorded event: `type` names the source bus and event (`repo.changed`, `lock.writeStart`). */
export interface RecordedEvent {
  /** Position in the shared order of all recorded events and calls (0-based). */
  readonly seq: number;
  readonly type: string;
  readonly event: unknown;
}

/** Payloads of the events recorded by a test session, by type. */
export interface KnownEvents extends RepoEventMap {
  'lock.writeStart': RepoLockEvents['writeStart'];
  'lock.writeEnd': RepoLockEvents['writeEnd'];
}

/**
 * Ordered log of events. `ofType` returns payloads (not wrappers) so assertions read
 * `events.ofType('repo.changed').map((e) => e.areas)`.
 */
export class RecordedEvents {
  readonly #items: RecordedEvent[] = [];
  readonly #next: () => number;

  constructor(next: () => number) {
    this.#next = next;
  }

  /** Every event in order. */
  get all(): readonly RecordedEvent[] {
    return this.#items;
  }

  get length(): number {
    return this.#items.length;
  }

  /** Event types in order (for ordering assertions). */
  get types(): readonly string[] {
    return this.#items.map((e) => e.type);
  }

  /** Payloads of events of `type`, in order. */
  ofType<K extends keyof KnownEvents>(type: K): readonly KnownEvents[K][];
  ofType(type: string): readonly unknown[];
  ofType(type: string): readonly unknown[] {
    return this.#items.filter((e) => e.type === type).map((e) => e.event);
  }

  /** Forgets everything recorded so far (the shared sequence keeps counting). */
  clear(): void {
    this.#items.length = 0;
  }

  /** @internal */
  record(type: string, event: unknown): void {
    this.#items.push({ seq: this.#next(), type, event });
  }
}

/** One call to an engine port method. */
export interface RecordedCall {
  readonly seq: number;
  /** The engine slot (`'status'`, `'commit'`, ...). */
  readonly port: string;
  readonly method: string;
  readonly args: readonly unknown[];
}

/** Sequence shared by events and calls so their interleaving can be asserted. */
export function makeSequence(): () => number {
  let n = 0;
  return () => n++;
}

const nonPortKeys: ReadonlySet<string> = new Set(['capabilities', 'dispose']);

/**
 * Wraps every port of `engine` so each method call is appended to `calls`. Return values (including
 * result streams) pass through untouched; non-function members are forwarded as they are.
 */
export function recordEngine(
  engine: GitEngine,
  calls: RecordedCall[],
  next: () => number,
): GitEngine {
  const wrapped: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(engine)) {
    if (nonPortKeys.has(key) || typeof value !== 'object' || value === null) {
      wrapped[key] = value;
      continue;
    }
    wrapped[key] = new Proxy(value, {
      get(target, prop): unknown {
        // Read on the target itself (not the proxy): a port class may use `#private` state in
        // its getters, which only the real instance can access.
        const member: unknown = Reflect.get(target, prop);
        if (typeof member !== 'function' || typeof prop !== 'string') return member;
        return (...args: unknown[]): unknown => {
          calls.push({ seq: next(), port: key, method: prop, args });
          // `typeof member === 'function'` was checked above.
          return (member as (...a: unknown[]) => unknown).apply(target, args);
        };
      },
    });
  }
  // Every key of `engine` was copied; the result has the same shape.
  const out = wrapped as unknown as GitEngine;
  return out;
}

/** Subscribes `fn` to several events of a bus-like object; returns one release. */
export function subscribeAll<M extends { [K in keyof M]: unknown }>(
  bus: {
    on<K extends keyof M>(k: K, fn: (event: M[K]) => void): Release;
  },
  types: readonly (keyof M & string)[],
  fn: (type: string, event: unknown) => void,
): Release {
  const releases = types.map((t) =>
    bus.on(t, (event) => {
      fn(t, event);
    }),
  );
  return {
    release: () => {
      for (const r of releases) r.release();
    },
  };
}
