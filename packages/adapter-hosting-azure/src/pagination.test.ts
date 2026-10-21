/** Continuation-token pagination (`x-ms-continuationtoken`) of Azure DevOps listings. */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { ok, secret } from '@git-averse/kernel';
import type { HttpRequest } from '@git-averse/ports';
import { FakeHttpClient, RecordingLogger, type FakeHttpResponse } from '@git-averse/testing';

import { forkId, repoId, sha } from './__fixtures__/fake-azure.js';
import { ImmediateClock, fastRetry, makeHarness, must, repo } from './__fixtures__/harness.js';
import { AzureApi, maxContinuationItems, maxContinuationPages } from './api.js';
import type { ProviderContext } from './hosting-types.js';

const url = 'https://dev.azure.com/acme/_apis/things';

function page(values: readonly unknown[], token?: string, bodyToken?: string): FakeHttpResponse {
  return {
    status: 200,
    headers: {
      'content-type': 'application/json',
      ...(token === undefined ? {} : { 'x-ms-continuationtoken': token }),
    },
    body: JSON.stringify({
      count: values.length,
      value: values,
      ...(bodyToken === undefined ? {} : { continuationToken: bodyToken }),
    }),
  };
}

/** An `AzureApi` whose every request is answered by `answer`; requests are recorded. */
function rig(answer: (req: HttpRequest, n: number) => FakeHttpResponse): {
  api: AzureApi;
  requests: URL[];
  logger: RecordingLogger;
} {
  const http = new FakeHttpClient();
  const requests: URL[] = [];
  http.route(
    () => true,
    (req) => {
      requests.push(new URL(req.url));
      return answer(req, requests.length);
    },
  );
  const logger = new RecordingLogger();
  const ctx: ProviderContext = {
    http,
    clock: new ImmediateClock(),
    logger,
    host: 'dev.azure.com',
    token: () => Promise.resolve(ok(secret('fake-azure-pat-0000'))),
  };
  return { api: new AzureApi(ctx, fastRetry), requests, logger };
}

/** Serves `total` items `{ i }` in pages of `size`, with `ct-<offset>` header tokens. */
function serve(total: number, size: number): (req: HttpRequest) => FakeHttpResponse {
  return (req) => {
    const token = new URL(req.url).searchParams.get('continuationToken');
    const start = token === null ? 0 : Number(token.slice(3));
    const values = Array.from({ length: Math.max(0, Math.min(size, total - start)) }, (_, k) => ({
      i: start + k,
    }));
    return page(values, start + size < total ? `ct-${start + size}` : undefined);
  };
}

describe('AzureApi.values', () => {
  it('follows header tokens, sends them back as continuationToken and keeps the order', async () => {
    const r = rig(serve(7, 3));
    const all = must(await r.api.values({ method: 'GET', url, query: { $top: 3 } }));
    expect(all.map((v) => v['i'])).toEqual([0, 1, 2, 3, 4, 5, 6]);
    expect(r.requests.map((u) => u.searchParams.get('continuationToken'))).toEqual([
      null,
      'ct-3',
      'ct-6',
    ]);
    // The caller's query and the api-version survive on every page.
    for (const u of r.requests) {
      expect(u.searchParams.get('$top')).toBe('3');
      expect(u.searchParams.get('api-version')).toBe('7.1');
    }
  });

  it('accepts a continuationToken in the body when the header is absent', async () => {
    const r = rig((_req, n) => (n === 1 ? page([{ i: 0 }], undefined, 'b1') : page([{ i: 1 }])));
    const all = must(await r.api.values({ method: 'GET', url }));
    expect(all.map((v) => v['i'])).toEqual([0, 1]);
    expect(r.requests[1]?.searchParams.get('continuationToken')).toBe('b1');
  });

  it('stops on an empty or repeated token instead of looping', async () => {
    const empty = rig(() => page([{ i: 0 }], ''));
    expect(must(await empty.api.values({ method: 'GET', url }))).toHaveLength(1);
    expect(empty.requests).toHaveLength(1);

    const stuck = rig(() => page([{ i: 0 }], 'same'));
    expect(must(await stuck.api.values({ method: 'GET', url }))).toHaveLength(2);
    expect(stuck.requests).toHaveLength(2);
  });

  it('is bounded in pages and items, and logs the truncation', async () => {
    const pages = rig((_req, n) => page([{ i: n }], `t${n}`));
    const all = must(await pages.api.values({ method: 'GET', url }));
    expect(pages.requests).toHaveLength(maxContinuationPages);
    expect(all).toHaveLength(maxContinuationPages);
    expect(pages.logger.find('azure.paging.truncated')).toHaveLength(1);

    const big = Array.from({ length: 4000 }, (_, i) => ({ i }));
    const items = rig((_req, n) => page(big, `t${n}`));
    const capped = must(await items.api.values({ method: 'GET', url }));
    expect(capped).toHaveLength(maxContinuationItems);
    expect(items.requests).toHaveLength(Math.ceil(maxContinuationItems / big.length));
  });

  it('propagates a failure on a later page and a non-object body', async () => {
    const r = rig((_req, n) =>
      n === 1
        ? page([{ i: 0 }], 'next')
        : { status: 404, body: '{"message":"gone","typeKey":"VssResourceNotFoundException"}' },
    );
    const res = await r.api.values({ method: 'GET', url });
    expect(!res.ok && res.error.code).toBe('NotFound');

    const bad = rig(() => ({ status: 200, body: '[1,2]' }));
    const b = await bad.api.values({ method: 'GET', url });
    expect(!b.ok && b.error.code).toBe('ParseError');
  });

  it('stops paging when the call is cancelled between pages', async () => {
    const ac = new AbortController();
    const r = rig((_req, n) => {
      if (n === 1) ac.abort();
      return page([{ i: n }], `t${n}`);
    });
    const res = await r.api.values({ method: 'GET', url }, { signal: ac.signal });
    expect(!res.ok && res.error.code).toBe('Cancelled');
    expect(r.requests).toHaveLength(1);
  });

  it('collects every item exactly once for any total and page size (property)', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.integer({ min: 0, max: 60 }),
        fc.integer({ min: 2, max: 9 }), // at most 30 pages: below the page cap
        async (total, size) => {
          const r = rig(serve(total, size));
          const all = must(await r.api.values({ method: 'GET', url }));
          expect(all.map((v) => v['i'])).toEqual(Array.from({ length: total }, (_, i) => i));
          expect(r.requests).toHaveLength(Math.max(1, Math.ceil(total / size)));
        },
      ),
      { numRuns: 60 },
    );
  });
});

describe('paged listings of the provider', () => {
  it('repos assembles an organisation listing across continuation pages', async () => {
    const h = makeHarness();
    h.azure.continuationPageSize = 1;
    for (const name of ['c', 'b', 'a']) {
      h.azure.repos.push({
        id: `88888888-8888-4888-8888-00000000000${name.charCodeAt(0) - 96}`,
        name,
        defaultBranch: 'refs/heads/main',
        initialized: true,
      });
    }
    const listed = must(await h.provider.repos({ owner: 'acme/Web', perPage: 100 }));
    const names = h.azure.repos.map((r) => r.name);
    expect(listed.items.map((r) => r.id.name)).toEqual(
      [...names].sort((a, b) => a.toLowerCase().localeCompare(b.toLowerCase())),
    );
    expect(listed.items).toHaveLength(h.azure.repos.length);
    expect(h.azure.count('GET', /\/_apis\/git\/repositories$/)).toBe(h.azure.repos.length);
    expect(h.azure.log.at(-1)?.query.get('continuationToken')).toBe(
      `ct-${h.azure.repos.length - 1}`,
    );
  });

  it('forks.list follows continuation pages', async () => {
    const h = makeHarness();
    h.azure.continuationPageSize = 1;
    h.azure.repos.push({
      id: '99999999-9999-4999-8999-999999999999',
      name: 'second-fork',
      defaultBranch: 'refs/heads/main',
      parentId: repoId,
      initialized: true,
    });
    const forks = h.azure.repos.filter((r) => r.parentId === repoId);
    expect(forks.length).toBeGreaterThanOrEqual(2);
    expect(forks.some((f) => f.id === forkId)).toBe(true);
    const page1 = must(await h.provider.forks.list(repo, { perPage: 100 }));
    expect(page1.items.map((r) => r.id.name).sort()).toEqual(forks.map((f) => f.name).sort());
    expect(h.azure.count('GET', /\/forks\//)).toBe(forks.length);
  });

  it('ciStatus finds a branch past the first page of prefix matches', async () => {
    const h = makeHarness();
    h.azure.continuationPageSize = 2;
    h.azure.refs.clear();
    for (let i = 0; i < 5; i++) h.azure.refs.set(`refs/heads/main-${i}`, sha(20 + i));
    h.azure.refs.set('refs/heads/main', sha(1));
    h.azure.statuses.push({ state: 'succeeded', genre: 'ci', name: 'lint' });
    const ci = must(await h.provider.ciStatus(repo, 'main'));
    expect(ci.sha).toBe(sha(1));
    expect(h.azure.count('GET', /\/refs$/)).toBe(3);
  });
});
