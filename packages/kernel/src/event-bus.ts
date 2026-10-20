/**
 * A typed, synchronous publish/subscribe bus (Observer pattern).
 */
import type { Release } from './call-options.js';

interface Subscription {
  readonly fn: (event: never) => void;
  active: boolean;
}

/**
 * Synchronous typed event bus. `M` maps event names to payload types.
 *
 * Listeners run in subscription order. A listener released during an `emit` is not called by
 * that `emit` if it has not run yet; a listener added during an `emit` first runs on the next
 * one. If listeners throw, the remaining listeners still run and the first error is rethrown
 * afterwards (an `AggregateError` when several threw): listener exceptions are defects.
 */
export class EventBus<M extends { [K in keyof M]: unknown }> {
  readonly #listeners = new Map<keyof M, Subscription[]>();
  #size = 0;

  /** Total number of active listeners across all events. */
  get size(): number {
    return this.#size;
  }

  /** Subscribes `fn` to `k`. `release()` unsubscribes; idempotent. */
  on<K extends keyof M>(k: K, fn: (event: M[K]) => void): Release {
    const sub: Subscription = { fn, active: true };
    const list = this.#listeners.get(k);
    if (list === undefined) this.#listeners.set(k, [sub]);
    else list.push(sub);
    this.#size++;
    return {
      release: () => {
        this.#remove(k, sub);
      },
    };
  }

  /** Subscribes `fn` to the next `k` event only. */
  once<K extends keyof M>(k: K, fn: (event: M[K]) => void): Release {
    const handle = this.on(k, (event) => {
      handle.release();
      fn(event);
    });
    return handle;
  }

  /** Delivers `event` synchronously to the current listeners of `k`. */
  emit<K extends keyof M>(k: K, event: M[K]): void {
    const list = this.#listeners.get(k);
    if (list === undefined || list.length === 0) return;
    const errors: unknown[] = [];
    for (const sub of list.slice()) {
      if (!sub.active) continue;
      try {
        // Subscriptions under key K were registered with listeners for M[K].
        (sub.fn as (event: M[K]) => void)(event);
      } catch (e: unknown) {
        errors.push(e);
      }
    }
    if (errors.length === 1) throw errors[0];
    if (errors.length > 1)
      throw new AggregateError(errors, `${String(errors.length)} event listeners threw`);
  }

  /** Number of active listeners for `k`. */
  listenerCount(k: keyof M): number {
    return this.#listeners.get(k)?.length ?? 0;
  }

  /** Removes every listener. */
  clear(): void {
    for (const list of this.#listeners.values()) for (const sub of list) sub.active = false;
    this.#listeners.clear();
    this.#size = 0;
  }

  #remove(k: keyof M, sub: Subscription): void {
    if (!sub.active) return;
    sub.active = false;
    this.#size--;
    const list = this.#listeners.get(k);
    if (list === undefined) return;
    const index = list.indexOf(sub);
    if (index !== -1) list.splice(index, 1);
    if (list.length === 0) this.#listeners.delete(k);
  }
}
