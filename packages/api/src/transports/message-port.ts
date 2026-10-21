/**
 * MessagePort transport (Adapter) for Node `worker_threads` ports and Electron's
 * `MessagePortMain`. Frames travel by structured clone, so typed arrays (graph rows, blob
 * bytes) arrive as typed arrays.
 */
import type { Release } from '@git-averse/kernel';

import { isEnvelope, type Envelope, type Transport } from '../envelope.js';

/**
 * The parts of a message port the transport uses. Node's `worker_threads.MessagePort` delivers
 * the value itself to `message` listeners; Electron's `MessagePortMain` delivers
 * `{ data, ports }` and needs `start()`. Both emit `close` when either end closes.
 */
export interface MessagePortLike {
  postMessage(value: unknown): void;
  on(event: 'message' | 'close', listener: (value: unknown) => void): unknown;
  off?(event: 'message' | 'close', listener: (value: unknown) => void): unknown;
  removeListener?(event: 'message' | 'close', listener: (value: unknown) => void): unknown;
  start?(): void;
  close(): void;
}

/** Options of {@link MessagePortTransport}. */
export interface MessagePortTransportOptions {
  /**
   * `node`: messages are envelopes; `electron`: messages are `{ data }` events; `auto`
   * (default): unwraps `{ data }` when the message is not an envelope itself.
   */
  readonly shape?: 'node' | 'electron' | 'auto';
  /** Called with messages that are not well-formed envelopes (they are dropped). */
  readonly onInvalid?: (message: unknown) => void;
}

function unwrap(message: unknown, shape: 'node' | 'electron' | 'auto'): unknown {
  if (shape === 'node') return message;
  if (typeof message !== 'object' || message === null || !('data' in message)) {
    return shape === 'electron' ? undefined : message;
  }
  if (shape === 'auto' && 'kind' in message) return message;
  return message.data;
}

/** A {@link Transport} over a message port. */
export class MessagePortTransport implements Transport {
  readonly #port: MessagePortLike;
  readonly #shape: 'node' | 'electron' | 'auto';
  readonly #onInvalid: ((message: unknown) => void) | undefined;
  readonly #listeners = new Set<(frame: Envelope) => void>();
  readonly #closeListeners = new Set<() => void>();
  readonly #onPortMessage = (message: unknown): void => {
    this.#receive(message);
  };
  readonly #onPortClose = (): void => {
    this.#shut();
  };
  #closed = false;

  constructor(port: MessagePortLike, opts: MessagePortTransportOptions = {}) {
    this.#port = port;
    this.#shape = opts.shape ?? 'auto';
    this.#onInvalid = opts.onInvalid;
    port.on('message', this.#onPortMessage);
    port.on('close', this.#onPortClose);
    // Electron's MessagePortMain queues messages until started; Node ports start on `on`.
    port.start?.();
  }

  /** Whether the transport (or its port) has closed. */
  get closed(): boolean {
    return this.#closed;
  }

  /**
   * Posts `frame`. Dropped after close. Throws (a defect the caller handles) when the frame
   * cannot be cloned.
   */
  send(frame: Envelope): void {
    if (this.#closed) return;
    this.#port.postMessage(frame);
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
    if (this.#closed) {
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

  /** Closes the port (the peer sees `close` too). Idempotent. */
  close(): void {
    if (this.#closed) return;
    this.#port.close();
    this.#shut();
  }

  #receive(message: unknown): void {
    if (this.#closed) return;
    const value = unwrap(message, this.#shape);
    if (!isEnvelope(value)) {
      this.#onInvalid?.(message);
      return;
    }
    for (const fn of [...this.#listeners]) fn(value);
  }

  #shut(): void {
    if (this.#closed) return;
    this.#closed = true;
    const port = this.#port;
    if (port.off !== undefined) {
      port.off('message', this.#onPortMessage);
      port.off('close', this.#onPortClose);
    } else if (port.removeListener !== undefined) {
      port.removeListener('message', this.#onPortMessage);
      port.removeListener('close', this.#onPortClose);
    }
    this.#listeners.clear();
    const listeners = [...this.#closeListeners];
    this.#closeListeners.clear();
    for (const fn of listeners) fn();
  }
}
