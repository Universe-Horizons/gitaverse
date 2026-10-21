import { describe, expect, it } from 'vitest';

import { InMemoryDocumentStore } from '@git-averse/testing';

import { codeOf, must } from './__fixtures__/fakes.js';
import {
  DefaultTrackerService,
  maxIssueLinksPerRepo,
  trackersDocumentName,
  type IssueLink,
} from './trackers.js';

const link = (n: number): IssueLink => ({
  providerId: 'fake',
  host: 'fake.example',
  owner: 'acme',
  name: 'app',
  number: n,
  key: `#${String(n)}`,
  title: `Issue ${String(n)}`,
  webUrl: `https://fake.example/acme/app/issues/${String(n)}`,
});

describe('DefaultTrackerService (F-125)', () => {
  it('defaults to the primary remote; repository setting beats the global one', async () => {
    const t = new DefaultTrackerService({ store: new InMemoryDocumentStore() });
    expect(must(await t.get('r1'))).toEqual({ config: { kind: 'remote' }, source: 'default' });
    must(await t.set('all', { kind: 'none' }));
    expect(must(await t.get('r1'))).toEqual({ config: { kind: 'none' }, source: 'global' });
    must(await t.set({ repoId: 'r1' }, { kind: 'remote', remote: 'upstream' }));
    expect(must(await t.get('r1'))).toEqual({
      config: { kind: 'remote', remote: 'upstream' },
      source: 'repository',
    });
    expect(must(await t.get('r2')).source).toBe('global');
    must(await t.clear('r1'));
    expect(must(await t.get('r1')).source).toBe('global');
  });

  it("'all' replaces every per-repository setting", async () => {
    const t = new DefaultTrackerService({ store: new InMemoryDocumentStore() });
    const other = {
      kind: 'repository',
      providerId: 'fake',
      host: 'fake.example',
      owner: 'acme',
      name: 'tracker',
    } as const;
    must(await t.set({ repoId: 'r1' }, { kind: 'none' }));
    must(await t.set({ repoId: 'r2' }, other));
    expect(must(await t.get('r2')).config).toEqual(other);
    must(await t.set('all', other));
    expect(must(await t.get('r1'))).toEqual({ config: other, source: 'global' });
  });

  it('rejects malformed settings and survives prototype-like keys', async () => {
    const t = new DefaultTrackerService({ store: new InMemoryDocumentStore() });
    expect(
      codeOf(
        await t.set(
          { repoId: 'r' },
          { kind: 'repository', providerId: '', host: 'h', owner: 'o', name: 'n' },
        ),
      ),
    ).toBe('InvalidArgument');
    expect(codeOf(await t.set({ repoId: 'r' }, { kind: 'bogus' } as never))).toBe(
      'InvalidArgument',
    );
    for (const id of ['__proto__', 'constructor', 'toString']) {
      expect(must(await t.get(id)).source).toBe('default');
      must(await t.set({ repoId: id }, { kind: 'none' }));
      expect(must(await t.get(id)).source).toBe('repository');
      must(await t.link(id, '__proto__', link(1)));
      expect(must(await t.links(id))['__proto__']).toEqual(link(1));
    }
    expect(must(await t.get('other')).source).toBe('default');
    expect(Object.prototype).not.toHaveProperty('kind');
  });

  it('records, replaces, lists and removes branch links (F-124)', async () => {
    const t = new DefaultTrackerService({ store: new InMemoryDocumentStore() });
    must(await t.link('r', 'feature/1-x', link(1)));
    must(await t.link('r', 'fix/2-y', link(2)));
    must(await t.link('r', 'feature/1-x', link(3)));
    expect(must(await t.links('r'))).toEqual({ 'fix/2-y': link(2), 'feature/1-x': link(3) });
    expect(must(await t.links('nothing'))).toEqual({});
    must(await t.unlink('r', 'fix/2-y'));
    must(await t.unlink('r', 'never'));
    expect(Object.keys(must(await t.links('r')))).toEqual(['feature/1-x']);
    expect(codeOf(await t.link('r', '', link(1)))).toBe('InvalidArgument');
    expect(codeOf(await t.link('r', 'b', { ...link(1), number: -1 }))).toBe('InvalidArgument');
  });

  it('keeps at most maxIssueLinksPerRepo links, dropping the oldest', async () => {
    const store = new InMemoryDocumentStore();
    const t = new DefaultTrackerService({ store });
    const links = [];
    for (let i = 0; i < maxIssueLinksPerRepo; i++)
      links.push({ repoId: 'r', branch: `b${String(i)}`, link: link(i + 1) });
    links.push({ repoId: 'other', branch: 'b0', link: link(5) });
    store.simulateExternalChange(trackersDocumentName, {
      version: 1,
      global: null,
      repos: [],
      links,
    });
    must(await t.link('r', 'newest', link(99_999)));
    const after = must(await t.links('r'));
    expect(Object.keys(after)).toHaveLength(maxIssueLinksPerRepo);
    expect(after['b0']).toBeUndefined();
    expect(after['newest']?.number).toBe(99_999);
    expect(must(await t.links('other'))['b0']?.number).toBe(5);
  });

  it('store failures and invalid data surface as errors', async () => {
    const store = new InMemoryDocumentStore();
    const t = new DefaultTrackerService({ store });
    store.failNext('read', 'Io');
    expect(codeOf(await t.get('r'))).toBe('Io');
    store.failNext('read', 'Io');
    expect(codeOf(await t.links('r'))).toBe('Io');
    store.simulateExternalChange(trackersDocumentName, {
      version: 1,
      global: { kind: 'x' },
      repos: [],
      links: [],
    });
    expect(codeOf(await t.get('r'))).toBe('ParseError');
  });
});
