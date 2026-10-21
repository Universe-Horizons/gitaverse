import { describe, expect, it } from 'vitest';

import { AppError, createResultStream, err, ok, type Result } from '@git-averse/kernel';

import type {
  FetchOptions,
  FetchResult,
  NetworkOperation,
  ProgressEvent,
} from '../remote/index.js';

import { codeOf, fakeSession, must } from './__fixtures__/fakes.js';
import { remotePortRefFetcher } from './ref-fetcher.js';

function op(r: Result<FetchResult>): NetworkOperation<FetchResult> {
  const stream = createResultStream<ProgressEvent>(async () => {
    await Promise.resolve();
    return ok({ count: 0, partial: false });
  });
  return Object.assign(stream, { result: Promise.resolve(r) });
}

describe('remotePortRefFetcher', () => {
  it('fetches exactly the PR refspec from the named remote and refreshes refs', async () => {
    const seen: FetchOptions[] = [];
    const f = remotePortRefFetcher({
      fetch: (_repo, opts) => {
        seen.push(opts);
        return op(ok({ updates: [] }));
      },
    });
    must(await f.fetchRef(fakeSession(), 'origin', '+refs/pull/7/head:refs/remotes/origin/pr/7'));
    must(await f.fetchRef(fakeSession(), 'up', '+refs/merge-requests/3/head:refs/remotes/up/pr/3'));
    expect(seen).toEqual([
      { remotes: ['origin'], refspecs: ['+refs/pull/7/head:refs/remotes/origin/pr/7'] },
      { remotes: ['up'], refspecs: ['+refs/merge-requests/3/head:refs/remotes/up/pr/3'] },
    ]);
  });

  it('refuses anything but a PR refspec, and passes fetch errors through', async () => {
    let calls = 0;
    const f = remotePortRefFetcher({
      fetch: () => {
        calls++;
        return op(
          err(AppError.create({ code: 'AuthFailed', message: { key: 'k', fallback: 'x' } })),
        );
      },
    });
    for (const spec of [
      '+refs/heads/*:refs/heads/*',
      'refs/pull/1/head:refs/heads/main',
      '--upload-pack=evil',
      '+refs/pull/1/head:refs/remotes/o/pr/1 x',
    ]) {
      expect(codeOf(await f.fetchRef(fakeSession(), 'origin', spec))).toBe('InvalidArgument');
    }
    expect(calls).toBe(0);
    expect(
      codeOf(
        await f.fetchRef(fakeSession(), 'origin', '+refs/pull/1/head:refs/remotes/origin/pr/1'),
      ),
    ).toBe('AuthFailed');
  });

  it('a refresh failure does not fail the fetch', async () => {
    const s = fakeSession();
    Object.defineProperty(s, 'refresh', {
      value: { forceRefresh: () => Promise.reject(new Error('x')) },
    });
    const f = remotePortRefFetcher({ fetch: () => op(ok({ updates: [] })) });
    must(await f.fetchRef(s, 'origin', '+refs/pull/1/head:refs/remotes/origin/pr/1'));
  });
});
