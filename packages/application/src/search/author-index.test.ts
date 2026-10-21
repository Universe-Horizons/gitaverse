import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { AppError, createResultStream, err } from '@git-averse/kernel';
import { RecordingLogger, scenarioBuilder } from '@git-averse/testing';

import { changed, linear, sessionOf } from '../queries/__fixtures__/harness.js';

import {
  AuthorIndex,
  emailKey,
  escapeRegex,
  groupAuthors,
  nameKey,
  resolveTeam,
  type AuthorSample,
} from './author-index.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

const sample = (name: string, email: string, commits = 1, lastTime = 0): AuthorSample => ({
  identity: { name, email },
  commits,
  lastTime,
});

async function openWith(authors: [string, string][]): Promise<TestSession> {
  const b = scenarioBuilder({ path: '/repo' });
  authors.forEach(([name, email], i) => {
    b.commit(`c${String(i)}`, { files: { 'f.txt': `${String(i)}\n` }, author: { name, email } });
  });
  const { s } = await sessionOf(b.build());
  sessions.push(s);
  return s;
}

describe('key helpers', () => {
  it('normalises e-mails and names', () => {
    expect(emailKey('  Ann@Example.COM ')).toBe('ann@example.com');
    expect(nameKey('  Ann   B.  Smith ')).toBe('ann b. smith');
    expect(nameKey('Café')).toBe(nameKey('Café'));
    expect(emailKey('')).toBe('');
  });

  it('escapes regular expression characters for both dialects', () => {
    expect(escapeRegex('a+b@x.org')).toBe('a[+]b@x[.]org');
    expect(escapeRegex('^$.|?*+()[]{}\\')).toBe(
      '\\^[$][.][|][?][*][+][(][)][[]' + '[]]' + '[{][}][\\]',
    );
    expect(escapeRegex('plain-text_1')).toBe('plain-text_1');
  });
});

describe('groupAuthors', () => {
  it('groups e-mails that differ only in case', () => {
    const g = groupAuthors([
      sample('Ann', 'ann@example.com', 3),
      sample('Ann', 'ANN@Example.com', 2),
      sample('Bob', 'bob@example.com', 1),
    ]);
    expect(g.map((x) => [x.name, x.commits, x.emails])).toEqual([
      ['Ann', 5, ['ann@example.com']],
      ['Bob', 1, ['bob@example.com']],
    ]);
  });

  it('groups different addresses used under one name, ignoring case and spacing', () => {
    const g = groupAuthors([
      sample('Ann Smith', 'ann@home.org', 2),
      sample('ann  smith', 'asmith@work.com', 5),
      sample('Cy', 'cy@x.org', 1),
    ]);
    expect(g).toHaveLength(2);
    expect(g[0]).toMatchObject({
      emails: ['ann@home.org', 'asmith@work.com'],
      commits: 7,
      key: 'ann@home.org',
    });
  });

  it('merges transitively (name links one address, address links another name)', () => {
    const g = groupAuthors([
      sample('A', 'a@x.org'),
      sample('A', 'shared@x.org'),
      sample('B', 'shared@x.org'),
      sample('B', 'b@x.org'),
    ]);
    expect(g).toHaveLength(1);
    expect(g[0]?.emails).toEqual(['a@x.org', 'b@x.org', 'shared@x.org']);
  });

  it('chooses the display name by commit count, then recency, then order', () => {
    expect(groupAuthors([sample('ann', 'a@x', 1), sample('Ann', 'a@x', 4)])[0]?.name).toBe('Ann');
    expect(
      groupAuthors([sample('A. Lee', 'a@x', 2, 100), sample('Alex Lee', 'a@x', 2, 200)])[0]?.name,
    ).toBe('Alex Lee');
    expect(groupAuthors([sample('Zed', 'a@x', 1, 5), sample('Abe', 'a@x', 1, 5)])[0]?.name).toBe(
      'Abe',
    );
  });

  it('reports the newest commit time and every spelling', () => {
    const g = groupAuthors([sample('Ann', 'a@x', 1, 10), sample('ANN', 'A@x', 1, 30)]);
    expect(g[0]?.lastTime).toBe(30);
    expect(g[0]?.identities).toHaveLength(2);
  });

  it('adds up identical spellings', () => {
    const g = groupAuthors([sample('Ann', 'a@x', 2), sample('Ann', 'a@x', 3)]);
    expect(g).toHaveLength(1);
    expect(g[0]?.commits).toBe(5);
    expect(g[0]?.identities).toHaveLength(1);
  });

  it('orders groups by commits, then name, then key', () => {
    const g = groupAuthors([
      sample('beta', 'b@x', 2),
      sample('Alpha', 'a@x', 2),
      sample('top', 't@x', 9),
    ]);
    expect(g.map((x) => x.name)).toEqual(['top', 'Alpha', 'beta']);
  });

  it('builds filter patterns from the raw e-mail spellings, escaped', () => {
    const g = groupAuthors([sample('Ann', 'ann+git@x.org'), sample('Ann', 'Ann+Git@X.org')]);
    expect(g[0]?.filter).toEqual(['<Ann[+]Git@X[.]org>', '<ann[+]git@x[.]org>']);
  });

  it('copes with empty names and empty e-mails', () => {
    const g = groupAuthors([
      sample('', 'ghost@x.org', 1),
      sample('Ann', '', 2),
      sample('Ann', 'ann@x.org', 1),
      sample('', '', 1),
    ]);
    // Ann with and without an address are one person; the anonymous pair stays separate.
    expect(g.map((x) => x.commits).sort()).toEqual([1, 1, 3]);
    const ann = g.find((x) => x.name === 'Ann');
    expect(ann?.emails).toEqual(['ann@x.org']);
    const noEmail = groupAuthors([sample('Solo', '', 1)])[0];
    expect(noEmail?.key).toBe('name:solo');
    expect(noEmail?.filter).toEqual(['^Solo [<]']);
  });

  it('returns no groups for no samples', () => {
    expect(groupAuthors([])).toEqual([]);
  });

  it('does not merge people whose names differ only beyond case', () => {
    expect(groupAuthors([sample('Ann Lee', 'a@x'), sample('Ann Leigh', 'b@x')])).toHaveLength(2);
  });
});

describe('resolveTeam', () => {
  const groups = groupAuthors([
    sample('Ann Smith', 'ann@x.org', 5),
    sample('Bob', 'bob@x.org', 3),
    sample('Cy', 'cy@x.org', 1),
  ]);

  it('selects the groups with a member by e-mail or name, ignoring case', () => {
    const t = resolveTeam(
      { id: 't', name: 'Core', members: ['BOB@x.org', ' ann  smith '] },
      groups,
    );
    expect(t.authors.map((a) => a.name)).toEqual(['Ann Smith', 'Bob']);
    expect(t.commits).toBe(8);
    expect(t.filter).toEqual(['<ann@x[.]org>', '<bob@x[.]org>']);
  });

  it('is empty for unknown members', () => {
    const t = resolveTeam({ id: 't', name: 'Nobody', members: ['zed@x.org'] }, groups);
    expect(t).toMatchObject({ authors: [], commits: 0, filter: [] });
  });
});

describe('AuthorIndex', () => {
  it('has no groups before the first load', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    expect(index.groups(s)).toEqual([]);
    expect(index.truncated(s)).toBe(false);
    expect(index.teams(s)).toEqual([]);
  });

  it('loads and groups the authors of the whole history', async () => {
    const s = await openWith([
      ['Ann', 'ann@x.org'],
      ['ANN', 'ANN@x.org'],
      ['Bob', 'bob@x.org'],
      ['Ann', 'ann@x.org'],
    ]);
    const index = new AuthorIndex();
    const r = await index.refresh(s);
    expect(r.ok && r.value.map((g) => [g.name, g.commits])).toEqual([
      ['Ann', 3],
      ['Bob', 1],
    ]);
    expect(index.groups(s)).toBe(r.ok ? r.value : undefined);
    const query = s.recorded.calls.filter((c) => c.method === 'search').map((c) => c.args[1]);
    expect(query).toMatchObject([{ refs: 'all' }]);
  });

  it('reads at most maxCommits and says so', async () => {
    const s = await openWith(
      Array.from({ length: 10 }, (_, i) => [`A${String(i)}`, `a${String(i)}@x.org`]),
    );
    const index = new AuthorIndex({ maxCommits: 4 });
    const r = await index.refresh(s);
    expect(r.ok && r.value.reduce((n, g) => n + g.commits, 0)).toBe(4);
    expect(index.truncated(s)).toBe(true);
    const all = new AuthorIndex({ maxCommits: 10 });
    await all.refresh(s);
    expect(all.truncated(s)).toBe(false);
  });

  it('can be fed by ingest', async () => {
    const s = await openWith([['x', 'x@x.org']]);
    const index = new AuthorIndex();
    const g = index.ingest(s, [sample('Zoe', 'z@x.org', 2)]);
    expect(index.groups(s)).toBe(g);
    expect(g[0]?.name).toBe('Zoe');
  });

  it('resolves configured teams against the loaded groups', async () => {
    const s = await openWith([
      ['Ann', 'ann@x.org'],
      ['Bob', 'bob@x.org'],
    ]);
    const index = new AuthorIndex({
      teams: () => [{ id: 't1', name: 'AuthorTeam', members: ['bob@x.org'] }],
    });
    expect(index.teams(s)[0]?.authors).toEqual([]);
    await index.refresh(s);
    expect(index.teams(s)[0]?.authors.map((a) => a.name)).toEqual(['Bob']);
  });

  it('fails with Cancelled for an aborted signal and keeps the previous groups', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    await index.refresh(s);
    const c = new AbortController();
    c.abort();
    const r = await index.refresh(s, { signal: c.signal });
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(index.groups(s)).toHaveLength(1);
  });

  it('cancels while reading', async () => {
    const s = await openWith(
      Array.from({ length: 20 }, (_, i) => [`A${String(i)}`, `a${String(i)}@x.org`]),
    );
    const index = new AuthorIndex();
    const c = new AbortController();
    const running = index.refresh(s, { signal: c.signal });
    c.abort();
    const r = await running;
    expect(!r.ok && r.error.code).toBe('Cancelled');
    expect(index.groups(s)).toEqual([]);
  });

  it('keeps the previous groups when the engine fails', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    await index.refresh(s);
    const failing = Object.create(s, {
      engine: {
        value: {
          ...s.engine,
          log: {
            ...s.engine.log,
            search: () =>
              createResultStream(async () =>
                err(AppError.create({ code: 'GitFailed', message: { key: 'x', fallback: 'x' } })),
              ),
          },
        },
      },
    }) as TestSession;
    const r = await index.refresh(failing);
    expect(!r.ok && r.error.code).toBe('GitFailed');
    expect(index.groups(s)).toHaveLength(1);
  });

  it('lets the newest load win when two overlap', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    const first = index.refresh(s);
    index.ingest(s, [sample('Newer', 'n@x.org')]);
    // The ingest happened after the refresh started, so the refresh must not overwrite it.
    const loaded = await first;
    expect(loaded.ok && loaded.value[0]?.name).toBe('Ann');
    expect(index.groups(s)[0]?.name).toBe('Newer');
    const second = index.refresh(s);
    const third = index.refresh(s);
    await Promise.all([second, third]);
    expect(index.groups(s)[0]?.name).toBe('Ann');
  });

  it('reloads when refs change, but not for other areas', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    index.attach(s);
    changed(s, ['worktree']);
    await new Promise((r) => setTimeout(r, 20));
    expect(index.groups(s)).toEqual([]);
    changed(s, ['refs']);
    await waitFor(() => index.groups(s).length === 1);
    expect(index.groups(s)[0]?.name).toBe('Ann');
  });

  it('coalesces a burst of ref changes into one running reload and one more', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    let searches = 0;
    const counting = Object.create(s, {
      engine: {
        value: {
          ...s.engine,
          log: {
            ...s.engine.log,
            search: (...args: Parameters<typeof s.engine.log.search>) => {
              searches++;
              return s.engine.log.search(...args);
            },
          },
        },
      },
    }) as TestSession;
    index.attach(counting);
    for (let i = 0; i < 10; i++) changed(s, ['refs']);
    await waitFor(() => index.groups(s).length === 1);
    await new Promise((r) => setTimeout(r, 30));
    expect(searches).toBe(2);
  });

  it('cancels a running background reload on release', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    const release = index.attach(s);
    changed(s, ['refs']);
    release.release();
    await new Promise((r) => setTimeout(r, 30));
    expect(index.groups(s)).toEqual([]);
  });

  it('stops following on release and on forget', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const index = new AuthorIndex();
    index.attach(s).release();
    changed(s, ['refs']);
    await new Promise((r) => setTimeout(r, 20));
    expect(index.groups(s)).toEqual([]);
    index.attach(s);
    index.attach(s);
    await index.refresh(s);
    index.forget(s.id);
    expect(index.groups(s)).toEqual([]);
    changed(s, ['refs']);
    await new Promise((r) => setTimeout(r, 20));
    expect(index.groups(s)).toEqual([]);
  });

  it('logs a failed background reload', async () => {
    const s = await openWith([['Ann', 'a@x.org']]);
    const logger = new RecordingLogger();
    const index = new AuthorIndex({ logger });
    const failing = Object.create(s, {
      engine: {
        value: {
          ...s.engine,
          log: {
            ...s.engine.log,
            search: () =>
              createResultStream(async () =>
                err(AppError.create({ code: 'GitFailed', message: { key: 'x', fallback: 'x' } })),
              ),
          },
        },
      },
    }) as TestSession;
    index.attach(failing);
    changed(s, ['refs']);
    await waitFor(() => logger.find('author refresh failed').length > 0);
  });

  it('reads many authors', async () => {
    const authors: [string, string][] = Array.from({ length: 300 }, (_, i) => [
      `Person ${String(i % 40)}`,
      `p${String(i % 40)}@x.org`,
    ]);
    const s = await openWith(authors);
    const index = new AuthorIndex();
    const r = await index.refresh(s);
    expect(r.ok && r.value).toHaveLength(40);
  });

  it('works on a linear fixture history', async () => {
    const { s } = await sessionOf(linear(9).build());
    sessions.push(s);
    const index = new AuthorIndex();
    const r = await index.refresh(s);
    expect(r.ok && r.value.map((g) => [g.name, g.commits])).toEqual([
      ['Author 0', 3],
      ['Author 1', 3],
      ['Author 2', 3],
    ]);
  });
});

async function waitFor(cond: () => boolean, ms = 2000): Promise<void> {
  const end = Date.now() + ms;
  while (!cond()) {
    if (Date.now() > end) throw new Error('timed out');
    await new Promise((r) => setTimeout(r, 5));
  }
}
