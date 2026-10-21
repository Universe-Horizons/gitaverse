import { afterEach, describe, expect, it } from 'vitest';

import type { TestSession } from '@git-averse/application-testing';
import { unsafeRepoRelativePath, unsafeRevspec } from '@git-averse/domain';

import { branchy, changed, sessionOf } from './__fixtures__/harness.js';
import { BlobService } from './blob-service.js';
import { DiffService } from './diff-service.js';
import { RefsService } from './refs-service.js';
import { StatusService } from './status-service.js';

const sessions: TestSession[] = [];
afterEach(async () => {
  for (const s of sessions.splice(0)) await s.dispose();
});

describe('cache hits and misses by area generation', () => {
  it('a refs bump invalidates the refs view but not diffs, blobs or status', async () => {
    const b = branchy();
    const { s, model } = await sessionOf(b.build());
    sessions.push(s);
    const refs = new RefsService();
    const diffs = new DiffService();
    const blobs = new BlobService();
    const status = new StatusService();
    const read = async () => {
      await refs.list(s);
      await diffs.summary(s, { kind: 'commit', oid: b.oid('m') }, {});
      await blobs.read(s, unsafeRevspec(b.oid('m')), unsafeRepoRelativePath('a.txt'), {
        maxBytes: 100,
      });
      await status.get(s);
    };
    await read();
    const counts = () => ({
      refs: model.callCount('refs.list'),
      diff: model.callCount('diff.summary'),
      blob: model.callCount('blob.read'),
      status: model.callCount('status.status'),
    });
    expect(counts()).toEqual({ refs: 1, diff: 1, blob: 1, status: 1 });
    await read();
    expect(counts()).toEqual({ refs: 1, diff: 1, blob: 1, status: 1 });
    changed(s, ['refs']);
    await read();
    // Status reports upstream tracking, so a refs change re-reads it too (SessionCaches areas).
    expect(counts()).toEqual({ refs: 2, diff: 1, blob: 1, status: 2 });
    changed(s, ['worktree']);
    await read();
    expect(counts()).toEqual({ refs: 2, diff: 1, blob: 1, status: 3 });
  });
});
