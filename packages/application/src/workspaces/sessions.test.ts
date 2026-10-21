import { describe, expect, it } from 'vitest';

import { ok } from '@git-averse/kernel';

import { FakeSessions, errorCode } from './__fixtures__/fakes.js';
import { withSession } from './internal/sessions.js';

function gate(): { promise: Promise<void>; open: () => void } {
  let open = (): void => undefined;
  const promise = new Promise<void>((r) => {
    open = r;
  });
  return { promise, open };
}

describe('withSession', () => {
  it('closes a session it opened once the last concurrent user is done', async () => {
    const s = new FakeSessions();
    const first = gate();
    const second = gate();
    const a = withSession(s, '/r/a', {}, async () => {
      await first.promise;
      return ok('a');
    });
    const b = withSession(s, '/r/a', {}, async (session) => {
      await second.promise;
      // Still usable: the other user finished but must not have closed it.
      expect(s.closed).toEqual([]);
      return ok(session.id);
    });
    first.open();
    expect((await a).ok).toBe(true);
    expect(s.closed).toEqual([]);
    second.open();
    expect(await b).toEqual(ok('s:/r/a'));
    expect(s.closed).toEqual(['s:/r/a']);
    expect(s.openCount).toBe(0);
  });

  it('never closes a session that was open before', async () => {
    const s = new FakeSessions();
    s.preopen('/r/a', 'background');
    const r = await withSession(s, '/r/a', {}, (_session, opened) => Promise.resolve(ok(opened)));
    expect(r).toEqual(ok(false));
    expect(s.closed).toEqual([]);
  });

  it('keeps the session when any concurrent user asked for keepOpen', async () => {
    const s = new FakeSessions();
    const g = gate();
    const a = withSession(s, '/r/a', {}, async () => {
      await g.promise;
      return ok(1);
    });
    const b = withSession(s, '/r/a', { visibility: 'hidden', keepOpen: true }, () =>
      Promise.resolve(ok(2)),
    );
    await b;
    g.open();
    await a;
    expect(s.closed).toEqual([]);
  });

  it('leaves a session the user took over, and closes after a throwing callback', async () => {
    const s = new FakeSessions();
    await withSession(s, '/r/a', {}, () => {
      s.take('/r/a', 'visible');
      return Promise.resolve(ok(undefined));
    });
    expect(s.closed).toEqual([]);
    const thrown = await withSession(s, '/r/b', {}, () => Promise.reject(new Error('boom')));
    expect(errorCode(thrown)).toBe('Internal');
    expect(s.closed).toEqual(['s:/r/b']);
  });
});
