/**
 * In-process transport (Adapter): two connected endpoints in one event loop, for the
 * `createCore` client, the CLI and tests.
 */
import type { Release } from '@git-averse/kernel';

import type { ClientTransport, Envelope, ServerTransport, Transport } from '../envelope.js';

/** Options of {@link InProcessTransport.pair}. */
export interface InProcessOptions {
  /**
   * Deliver a structured clone of each frame, as a MessagePort would (default false: frames
   * are passed by reference, which is faster but lets the two sides share objects).
   */
  readonly clone?: boolean;
}

class Endpoint implements Transport {
  readonly #listeners = new Set<(frame: Envelope) => void>();
  readonly #closeListeners = new Set<() => void>();
  readonly #clone: boolean;
  peer: Endpoint | undefined;
  closed = false;

  constructor(clone: boolean) {
    this.#clone = clone;
  }

  send(frame: Envelope): void {
    const peer = this.peer;
    if (this.closed || peer === undefined || peer.closed) return;
    const delivered = this.#clone ? structuredClone(frame) : frame;
    // Asynchronous like a real port: no re-entrancy into the sender.
    void Promise.resolve().then(() => {
      peer.deliver(delivered);
    });
  }

  deliver(frame: Envelope): void {
    if (this.closed) return;
    for (const fn of [...this.#listeners]) fn(frame);
  }

  onMessage(fn: (frame: Envelope) => void): Release {
    const listener = (frame: Envelope): void => {
      fn(frame);
    };
    this.#listeners.add(listener);
    return {
      release: () => {
        this.#listeners.delete(listener);
      },
    };
  }

  onClose(fn: () => void): Release {
    if (this.closed) {
      fn();
      return { release: () => undefined };
    }
    const listener = (): void => {
      fn();
    };
    this.#closeListeners.add(listener);
    return {
      release: () => {
        this.#closeListeners.delete(listener);
      },
    };
  }

  /** Closes both ends (as closing one end of a MessageChannel does). Idempotent. */
  close(): void {
    this.#shut();
    this.peer?.shutFromPeer();
  }

  shutFromPeer(): void {
    this.#shut();
  }

  #shut(): void {
    if (this.closed) return;
    this.closed = true;
    this.#listeners.clear();
    const listeners = [...this.#closeListeners];
    this.#closeListeners.clear();
    for (const fn of listeners) fn();
  }
}

/** Factory of connected in-process endpoints. */
// A class (not a function) to match the plan's `InProcessTransport.pair()` interface.
// eslint-disable-next-line @typescript-eslint/no-extraneous-class
export class InProcessTransport {
  private constructor() {
    // Static factory only.
  }

  /** A connected `[client, server]` pair. Frames are delivered asynchronously, in order. */
  static pair(opts: InProcessOptions = {}): [ClientTransport, ServerTransport] {
    const clone = opts.clone ?? false;
    const a = new Endpoint(clone);
    const b = new Endpoint(clone);
    a.peer = b;
    b.peer = a;
    return [a, b];
  }
}
