import { describe, expect, it } from 'vitest';

import type { GitEngine } from '@git-averse/ports';

import {
  RecordedEvents,
  makeSequence,
  recordEngine,
  subscribeAll,
  type RecordedCall,
} from './recorder.js';

describe('RecordedEvents', () => {
  it('keeps order and numbers events from the shared sequence', () => {
    const next = makeSequence();
    const e = new RecordedEvents(next);
    e.record('a', 1);
    next();
    e.record('b', 2);
    e.record('a', 3);
    expect(e.types).toEqual(['a', 'b', 'a']);
    expect(e.all.map((x) => x.seq)).toEqual([0, 2, 3]);
    expect(e.ofType('a')).toEqual([1, 3]);
    expect(e.length).toBe(3);
    e.clear();
    expect(e.all).toEqual([]);
  });
});

describe('recordEngine', () => {
  const engine = {
    capabilities: { marker: true },
    status: {
      async status(a: number, b: string) {
        await Promise.resolve();
        return `${String(a)}${b}`;
      },
      value: 42,
    },
    dispose: () => Promise.resolve(),
    inert: undefined,
  } as unknown as GitEngine;

  it('records calls in order with their arguments and passes results through', async () => {
    const calls: RecordedCall[] = [];
    const wrapped = recordEngine(engine, calls, makeSequence());
    const status = wrapped.status as unknown as {
      status(a: number, b: string): Promise<string>;
      value: number;
    };
    expect(await status.status(1, 'x')).toBe('1x');
    await status.status(2, 'y');
    expect(calls.map((c) => [c.port, c.method, c.args])).toEqual([
      ['status', 'status', [1, 'x']],
      ['status', 'status', [2, 'y']],
    ]);
    expect(calls.map((c) => c.seq)).toEqual([0, 1]);
  });

  it('forwards non-function members, capabilities and dispose untouched', () => {
    const calls: RecordedCall[] = [];
    const wrapped = recordEngine(engine, calls, makeSequence());
    expect(wrapped.capabilities).toBe(engine.capabilities);
    expect(wrapped.dispose).toBe(engine.dispose);
    expect((wrapped.status as unknown as { value: number }).value).toBe(42);
    expect(calls).toEqual([]);
  });

  it('works on class-based ports whose getters read private state', () => {
    class CountingPort {
      #calls = 0;
      get count(): number {
        return this.#calls;
      }
      bump(): number {
        this.#calls++;
        return this.#calls;
      }
    }
    const calls: RecordedCall[] = [];
    const wrapped = recordEngine(
      { refs: new CountingPort() } as unknown as GitEngine,
      calls,
      makeSequence(),
    );
    const port = wrapped.refs as unknown as CountingPort;
    expect(port.bump()).toBe(1);
    expect(port.count).toBe(1);
    expect(calls.map((c) => c.method)).toEqual(['bump']);
  });

  it('records a call that throws synchronously, then rethrows', () => {
    const throwing = {
      refs: {
        boom() {
          throw new Error('boom');
        },
      },
    } as unknown as GitEngine;
    const calls: RecordedCall[] = [];
    const wrapped = recordEngine(throwing, calls, makeSequence());
    expect(() => {
      (wrapped.refs as unknown as { boom(): void }).boom();
    }).toThrow('boom');
    expect(calls).toHaveLength(1);
  });
});

describe('subscribeAll', () => {
  it('subscribes to all given types and releases them together', () => {
    const handlers = new Map<string, ((e: unknown) => void)[]>();
    const released: string[] = [];
    const bus = {
      on(k: string, fn: (e: unknown) => void) {
        handlers.set(k, [...(handlers.get(k) ?? []), fn]);
        return { release: () => void released.push(k) };
      },
    };
    const seen: [string, unknown][] = [];
    const r = subscribeAll<Record<string, unknown>>(bus as never, ['x', 'y'], (t, e) => {
      seen.push([t, e]);
    });
    handlers.get('x')?.[0]?.(1);
    handlers.get('y')?.[0]?.(2);
    expect(seen).toEqual([
      ['x', 1],
      ['y', 2],
    ]);
    r.release();
    expect(released).toEqual(['x', 'y']);
  });
});
