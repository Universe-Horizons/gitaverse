import { describe, expect, it } from 'vitest';

import { sha } from './__fixtures__/fake-azure.js';
import { makeHarness, must, repo } from './__fixtures__/harness.js';

const code = (r: { ok: boolean; error?: { code: string } }): string =>
  r.ok ? 'ok' : (r.error?.code ?? '?');

describe('ciStatus', () => {
  it('combines commit statuses and builds of the commit', async () => {
    const h = makeHarness();
    h.azure.statuses.push({ state: 'succeeded', genre: 'ci', name: 'lint' });
    h.azure.builds.push(
      {
        sourceVersion: sha(2),
        status: 'completed',
        result: 'succeeded',
        definition: 'CI',
        number: '1',
      },
      {
        sourceVersion: sha(9),
        status: 'completed',
        result: 'failed',
        definition: 'Other',
        number: '2',
      },
    );
    const ci = must(await h.provider.ciStatus(repo, sha(2)));
    expect(ci.state).toBe('success');
    expect(ci.checks.map((c) => c.name)).toEqual(['ci/unit', 'ci/lint', 'build/CI']);
    expect(ci.url).toBe(`https://dev.azure.com/acme/Web/_git/app/commit/${sha(2)}`);
    expect(ci.sha).toBe(sha(2));
  });

  it('resolves branches and tags through the refs API', async () => {
    const h = makeHarness();
    expect(must(await h.provider.ciStatus(repo, 'feature')).sha).toBe(sha(2));
    expect(must(await h.provider.ciStatus(repo, 'refs/heads/main')).sha).toBe(sha(1));
    h.azure.refs.set('refs/tags/v1', sha(2));
    expect(must(await h.provider.ciStatus(repo, 'v1')).sha).toBe(sha(2));
    expect(h.azure.log.find((l) => l.path.endsWith('/refs'))?.query.get('filter')).toBe(
      'heads/feature',
    );
  });

  it('prefers a branch over a tag of the same name and does not match prefixes', async () => {
    const h = makeHarness();
    h.azure.refs.set('refs/tags/feature', sha(1));
    expect(must(await h.provider.ciStatus(repo, 'feature')).sha).toBe(sha(2));
    expect(code(await h.provider.ciStatus(repo, 'feat'))).toBe('NotFound');
  });

  it('reports unknown refs and short hashes that are not refs as NotFound', async () => {
    const h = makeHarness();
    expect(code(await h.provider.ciStatus(repo, 'nope'))).toBe('NotFound');
    expect(code(await h.provider.ciStatus(repo, 'abc1234'))).toBe('NotFound');
  });

  it('uses only the newest status per context', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p.endsWith('/statuses'),
      () => ({
        status: 200,
        body: JSON.stringify({
          value: [
            { state: 'failed', context: { genre: 'ci', name: 'unit' } },
            { state: 'succeeded', context: { genre: 'ci', name: 'unit' } },
            { state: 'notApplicable', context: { name: 'skip' } },
          ],
        }),
      }),
    );
    const ci = must(await h.provider.ciStatus(repo, sha(2)));
    expect(ci.checks).toHaveLength(1);
    expect(ci.state).toBe('failure');
  });

  it('is none when nothing reported, and states rank failure over pending over success', async () => {
    const h = makeHarness();
    h.azure.statuses.length = 0;
    expect(must(await h.provider.ciStatus(repo, sha(2)))).toMatchObject({
      state: 'none',
      checks: [],
    });
    h.azure.statuses.push({ state: 'succeeded', name: 'a' }, { state: 'pending', name: 'b' });
    expect(must(await h.provider.ciStatus(repo, sha(2))).state).toBe('pending');
    h.azure.builds.push({
      sourceVersion: sha(2),
      status: 'completed',
      result: 'failed',
      definition: 'CI',
      number: '1',
    });
    expect(must(await h.provider.ciStatus(repo, sha(2))).state).toBe('failure');
  });

  it('still reports statuses when builds cannot be read, but fails when statuses cannot', async () => {
    const h = makeHarness();
    h.azure.inject(
      (_m, p) => p.endsWith('/builds'),
      () => ({ status: 403, body: '{"message":"no build scope"}' }),
    );
    expect(must(await h.provider.ciStatus(repo, sha(2))).checks).toHaveLength(1);
    expect(h.logger.find('azure.ci.builds.skipped')).toHaveLength(1);
    const e = makeHarness();
    e.azure.inject(
      (_m, p) => p.endsWith('/statuses'),
      () => ({ status: 403, body: '{"message":"denied"}' }),
    );
    expect(code(await e.provider.ciStatus(repo, sha(2)))).toBe('AuthFailed');
  });

  it('keeps cancellation during the build lookup', async () => {
    const h = makeHarness();
    const ac = new AbortController();
    h.azure.inject(
      (_m, p) => p.endsWith('/builds'),
      () => {
        ac.abort();
        return undefined;
      },
    );
    expect(code(await h.provider.ciStatus(repo, sha(2), { signal: ac.signal }))).toBe('Cancelled');
  });

  it('lower-cases hashes', async () => {
    const h = makeHarness();
    must(
      await h.provider.ciStatus(
        repo,
        sha(2)
          .toUpperCase()
          .replace(/^0+/, (z) => z),
      ),
    );
    expect(h.azure.log.some((l) => l.path.includes(`/commits/${sha(2)}/statuses`))).toBe(true);
  });
});

describe('templates', () => {
  it('returns the first template location as default', async () => {
    const h = makeHarness();
    expect(must(await h.provider.templates(repo))).toEqual([
      { name: 'default', body: '## Summary\n' },
    ]);
  });

  it('returns an empty list when there are none', async () => {
    const h = makeHarness();
    h.azure.templates.clear();
    expect(must(await h.provider.templates(repo))).toEqual([]);
  });

  it('adds named templates from the template folder; default.md becomes the default', async () => {
    const h = makeHarness();
    h.azure.templates.clear();
    h.azure.templates.set('/.azuredevops/pull_request_template/default.md', 'DEFAULT');
    h.azure.templates.set('/.azuredevops/pull_request_template/hotfix.md', 'HOTFIX');
    h.azure.templates.set('/.azuredevops/pull_request_template/Feature.MD', 'FEATURE');
    h.azure.templates.set('/.azuredevops/pull_request_template/notes.txt', 'ignored');
    const t = must(await h.provider.templates(repo));
    expect(t.map((x) => x.name)).toEqual(['default', 'Feature.MD', 'hotfix.md']);
    expect(t[0]?.body).toBe('DEFAULT');
  });

  it('finds templates case-insensitively in the other conventional places', async () => {
    const h = makeHarness();
    h.azure.templates.clear();
    h.azure.templates.set('/docs/Pull_Request_Template.md', 'DOCS');
    expect(must(await h.provider.templates(repo))).toEqual([{ name: 'default', body: 'DOCS' }]);
  });

  it('keeps the file path as the name of further templates and caps the list', async () => {
    const h = makeHarness();
    h.azure.templates.clear();
    for (let i = 0; i < 40; i++)
      h.azure.templates.set(
        `/.azuredevops/pull_request_template/t${String(i).padStart(2, '0')}.md`,
        `T${i}`,
      );
    expect(must(await h.provider.templates(repo))).toHaveLength(20);
  });

  it('skips oversized templates but fails on access errors', async () => {
    const h = makeHarness();
    h.azure.templates.set('/.azuredevops/pull_request_template.md', 'x'.repeat(256 * 1024 + 1));
    expect(must(await h.provider.templates(repo))).toEqual([]);
    const e = makeHarness();
    e.azure.inject(
      (_m, p) => p.endsWith('/items'),
      () => ({ status: 401, body: '{"message":"no"}' }),
    );
    expect(code(await e.provider.templates(repo))).toBe('AuthFailed');
  });

  it('requests plain text from the default branch', async () => {
    const h = makeHarness();
    must(await h.provider.templates(repo));
    const first = h.azure.log.find((l) => l.path.endsWith('/items'));
    expect(first?.headers['accept']).toBe('text/plain');
    expect(first?.query.get('$format')).toBe('text');
    expect(first?.query.has('versionDescriptor.version')).toBe(false);
  });
});
