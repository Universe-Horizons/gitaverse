import { describe, expect, it } from 'vitest';

import { AppError, err, ok, type AsyncResult } from '@git-averse/kernel';

import { CompositeCommand, type CompositeStep } from './composite.js';

const failure = (code: 'AuthFailed' | 'NothingToCommit' = 'AuthFailed') =>
  AppError.create({ code, message: { key: 'x', fallback: 'x' } });

function step(name: string, r: () => AsyncResult<unknown>, ran: string[]): CompositeStep {
  return {
    name,
    run: () => {
      ran.push(name);
      return r();
    },
  };
}

describe('CompositeCommand', () => {
  it('runs every step and reports completed', async () => {
    const ran: string[] = [];
    const c = new CompositeCommand('c', [
      step('a', () => Promise.resolve(ok(1)), ran),
      step('b', () => Promise.resolve(ok('two')), ran),
    ]);
    expect(c.name).toBe('c');
    expect(await c.run()).toEqual(
      ok({
        status: 'completed',
        steps: [
          { name: 'a', status: 'ok', value: 1 },
          { name: 'b', status: 'ok', value: 'two' },
        ],
      }),
    );
    expect(ran).toEqual(['a', 'b']);
  });

  it('returns the first step error unchanged when nothing was done', async () => {
    const ran: string[] = [];
    const e = failure('NothingToCommit');
    const r = await new CompositeCommand('c', [
      step('a', () => Promise.resolve(err(e)), ran),
      step('b', () => Promise.resolve(ok(2)), ran),
    ]).run();
    expect(r).toEqual(err(e));
    expect(ran).toEqual(['a']);
  });

  it('keeps earlier steps and skips later ones when a middle step fails (partial)', async () => {
    const ran: string[] = [];
    const e = failure();
    const r = await new CompositeCommand('c', [
      step('commit', () => Promise.resolve(ok('oid')), ran),
      step('push', () => Promise.resolve(err(e)), ran),
      step('notify', () => Promise.resolve(ok(true)), ran),
    ]).run();
    expect(r).toEqual(
      ok({
        status: 'partial',
        steps: [
          { name: 'commit', status: 'ok', value: 'oid' },
          { name: 'push', status: 'failed', error: e },
          { name: 'notify', status: 'skipped' },
        ],
      }),
    );
    expect(ran).toEqual(['commit', 'push']);
  });

  it('skips the remaining steps once the signal aborted after the first step', async () => {
    const ran: string[] = [];
    const ac = new AbortController();
    const r = await new CompositeCommand('c', [
      step(
        'a',
        () => {
          ac.abort();
          return Promise.resolve(ok(1));
        },
        ran,
      ),
      step('b', () => Promise.resolve(ok(2)), ran),
    ]).run({ signal: ac.signal });
    expect(r.ok && r.value.status).toBe('partial');
    expect(r.ok && r.value.steps[1]).toEqual({ name: 'b', status: 'skipped' });
    expect(ran).toEqual(['a']);
  });

  it('an empty composite completes', async () => {
    expect(await new CompositeCommand('none', []).run()).toEqual(
      ok({ status: 'completed', steps: [] }),
    );
  });
});
