/**
 * Throttle and coalesce of outgoing events (architecture.md §9.4): `repo.changed` is merged per
 * repository within a window, `graph.progress` is spaced per handle. Everything else passes
 * straight through. Time comes from the injected clock.
 */
import type { Release, TimerSource } from '@git-averse/kernel';

import type { EventScope } from '../method-group.js';

/** Merge events with the same key that arrive within `windowMs` into one, sent at its end. */
export interface CoalescePolicy {
  readonly kind: 'coalesce';
  readonly windowMs: number;
  key(payload: unknown): string;
  merge(older: unknown, newer: unknown): unknown;
}

/**
 * At most one event per key every `windowMs`: the first goes out at once, later ones within the
 * window are replaced by the newest, which goes out when the window ends. `flushNow` events
 * (e.g. a final `complete: true`) go out at once and drop the pending one.
 */
export interface ThrottlePolicy {
  readonly kind: 'throttle';
  readonly windowMs: number;
  key(payload: unknown): string;
  flushNow(payload: unknown): boolean;
}

export type EventPolicy = CoalescePolicy | ThrottlePolicy;

/** Delivers a shaped event. */
export type Deliver = (event: string, payload: unknown, scope: EventScope | undefined) => void;

interface Pending {
  payload: unknown;
  scope: EventScope | undefined;
}

interface CoalesceState extends Pending {
  timer: Release;
}

interface ThrottleState {
  pending: Pending | undefined;
  timer: Release;
}

/** Applies {@link EventPolicy}s per event name. */
export class EventShaper {
  readonly #clock: TimerSource;
  readonly #deliver: Deliver;
  readonly #policies: ReadonlyMap<string, EventPolicy>;
  readonly #coalescing = new Map<string, CoalesceState>();
  readonly #throttling = new Map<string, ThrottleState>();
  #disposed = false;

  constructor(
    clock: TimerSource,
    deliver: Deliver,
    policies: Readonly<Record<string, EventPolicy>>,
  ) {
    this.#clock = clock;
    this.#deliver = deliver;
    this.#policies = new Map(Object.entries(policies));
  }

  /** Number of keys with a pending or recent event (diagnostics and tests). */
  get pending(): number {
    return this.#coalescing.size + this.#throttling.size;
  }

  push(event: string, payload: unknown, scope?: EventScope): void {
    if (this.#disposed) return;
    const policy = this.#policies.get(event);
    if (policy === undefined || policy.windowMs <= 0) {
      this.#deliver(event, payload, scope);
      return;
    }
    const key = `${event}\0${policy.key(payload)}`;
    if (policy.kind === 'coalesce') this.#coalesce(event, key, policy, payload, scope);
    else this.#throttle(event, key, policy, payload, scope);
  }

  #coalesce(
    event: string,
    key: string,
    policy: CoalescePolicy,
    payload: unknown,
    scope: EventScope | undefined,
  ): void {
    const current = this.#coalescing.get(key);
    if (current !== undefined) {
      current.payload = policy.merge(current.payload, payload);
      current.scope = scope;
      return;
    }
    const timer = this.#clock.setTimeout(() => {
      const state = this.#coalescing.get(key);
      this.#coalescing.delete(key);
      if (state !== undefined) this.#deliver(event, state.payload, state.scope);
    }, policy.windowMs);
    this.#coalescing.set(key, { payload, scope, timer });
  }

  #throttle(
    event: string,
    key: string,
    policy: ThrottlePolicy,
    payload: unknown,
    scope: EventScope | undefined,
  ): void {
    const state = this.#throttling.get(key);
    if (policy.flushNow(payload)) {
      if (state !== undefined) {
        state.timer.release();
        this.#throttling.delete(key);
      }
      this.#deliver(event, payload, scope);
      return;
    }
    if (state !== undefined) {
      state.pending = { payload, scope };
      return;
    }
    this.#deliver(event, payload, scope);
    this.#arm(event, key, policy.windowMs);
  }

  /** Opens a throttle window for `key`; at its end the pending event (if any) goes out. */
  #arm(event: string, key: string, windowMs: number): void {
    const state: ThrottleState = {
      pending: undefined,
      timer: this.#clock.setTimeout(() => {
        const pending = state.pending;
        this.#throttling.delete(key);
        if (pending === undefined) return;
        this.#deliver(event, pending.payload, pending.scope);
        this.#arm(event, key, windowMs);
      }, windowMs),
    };
    this.#throttling.set(key, state);
  }

  /** Drops pending events and timers. Idempotent. */
  dispose(): void {
    this.#disposed = true;
    for (const s of this.#coalescing.values()) s.timer.release();
    for (const s of this.#throttling.values()) s.timer.release();
    this.#coalescing.clear();
    this.#throttling.clear();
  }
}
