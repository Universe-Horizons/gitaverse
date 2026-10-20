import { describe, expect, it, vi } from 'vitest';

import { EventBus } from './event-bus.js';

interface Events {
  'repo.changed': { readonly areas: readonly string[] };
  'op.finished': { readonly id: number };
}

describe('EventBus', () => {
  it('delivers events to listeners of that name in subscription order', () => {
    const bus = new EventBus<Events>();
    const calls: string[] = [];
    bus.on('repo.changed', (e) => calls.push(`a:${e.areas.join(',')}`));
    bus.on('repo.changed', (e) => calls.push(`b:${e.areas.join(',')}`));
    bus.on('op.finished', (e) => calls.push(`op:${String(e.id)}`));
    bus.emit('repo.changed', { areas: ['refs', 'head'] });
    bus.emit('op.finished', { id: 7 });
    expect(calls).toEqual(['a:refs,head', 'b:refs,head', 'op:7']);
  });

  it('emit without listeners is a no-op', () => {
    const bus = new EventBus<Events>();
    expect(() => {
      bus.emit('op.finished', { id: 1 });
    }).not.toThrow();
  });

  it('release unsubscribes, is idempotent and updates size', () => {
    const bus = new EventBus<Events>();
    const fn = vi.fn();
    const h = bus.on('op.finished', fn);
    const other = bus.on('op.finished', () => undefined);
    expect(bus.size).toBe(2);
    expect(bus.listenerCount('op.finished')).toBe(2);
    h.release();
    h.release();
    expect(bus.size).toBe(1);
    bus.emit('op.finished', { id: 1 });
    expect(fn).not.toHaveBeenCalled();
    other.release();
    expect(bus.size).toBe(0);
    expect(bus.listenerCount('op.finished')).toBe(0);
  });

  it('a listener released during emit (not yet called) is skipped', () => {
    const bus = new EventBus<Events>();
    const calls: string[] = [];
    const handles: { second?: { release(): void } } = {};
    bus.on('op.finished', () => {
      calls.push('first');
      handles.second?.release();
    });
    handles.second = bus.on('op.finished', () => calls.push('second'));
    bus.on('op.finished', () => calls.push('third'));
    bus.emit('op.finished', { id: 1 });
    expect(calls).toEqual(['first', 'third']);
  });

  it('a listener releasing itself during emit does not disturb the others', () => {
    const bus = new EventBus<Events>();
    const calls: string[] = [];
    const self = bus.on('op.finished', () => {
      calls.push('self');
      self.release();
    });
    bus.on('op.finished', () => calls.push('next'));
    bus.emit('op.finished', { id: 1 });
    bus.emit('op.finished', { id: 2 });
    expect(calls).toEqual(['self', 'next', 'next']);
  });

  it('a listener added during emit first runs on the next emit', () => {
    const bus = new EventBus<Events>();
    const calls: number[] = [];
    bus.once('op.finished', () => {
      bus.on('op.finished', (e) => calls.push(e.id));
    });
    bus.emit('op.finished', { id: 1 });
    bus.emit('op.finished', { id: 2 });
    expect(calls).toEqual([2]);
  });

  it('once fires a single time and can be released before firing', () => {
    const bus = new EventBus<Events>();
    const fn = vi.fn();
    bus.once('op.finished', fn);
    bus.emit('op.finished', { id: 1 });
    bus.emit('op.finished', { id: 2 });
    expect(fn).toHaveBeenCalledTimes(1);
    expect(fn).toHaveBeenCalledWith({ id: 1 });
    expect(bus.size).toBe(0);
    const never = vi.fn();
    bus.once('op.finished', never).release();
    bus.emit('op.finished', { id: 3 });
    expect(never).not.toHaveBeenCalled();
  });

  it('runs every listener even if one throws, then rethrows that error', () => {
    const bus = new EventBus<Events>();
    const after = vi.fn();
    bus.on('op.finished', () => {
      throw new Error('listener bug');
    });
    bus.on('op.finished', after);
    expect(() => {
      bus.emit('op.finished', { id: 1 });
    }).toThrow('listener bug');
    expect(after).toHaveBeenCalledTimes(1);
  });

  it('aggregates several listener errors', () => {
    const bus = new EventBus<Events>();
    bus.on('op.finished', () => {
      throw new Error('one');
    });
    bus.on('op.finished', () => {
      throw new Error('two');
    });
    try {
      bus.emit('op.finished', { id: 1 });
      expect.unreachable();
    } catch (e: unknown) {
      expect(e).toBeInstanceOf(AggregateError);
      expect((e as AggregateError).errors).toHaveLength(2);
    }
  });

  it('clear removes all listeners; releasing afterwards is harmless', () => {
    const bus = new EventBus<Events>();
    const fn = vi.fn();
    const h = bus.on('repo.changed', fn);
    bus.on('op.finished', fn);
    bus.clear();
    expect(bus.size).toBe(0);
    h.release();
    expect(bus.size).toBe(0);
    bus.emit('repo.changed', { areas: [] });
    expect(fn).not.toHaveBeenCalled();
  });

  it('accepts type-alias event maps', () => {
    // eslint-disable-next-line @typescript-eslint/consistent-type-definitions -- the case under test
    type Map = { tick: number };
    const bus = new EventBus<Map>();
    const seen: number[] = [];
    bus.on('tick', (n) => seen.push(n));
    bus.emit('tick', 3);
    expect(seen).toEqual([3]);
  });
});
