import { createHash } from 'node:crypto';

import { describe, expect, it } from 'vitest';

import { scenarioBuilder } from '@git-averse/testing';

import { observableStateOfScenario } from './model-state.js';

const sha1 = (text: string) =>
  createHash('sha1')
    .update(`blob ${String(Buffer.byteLength(text))}\0${text}`)
    .digest('hex');

describe('observableStateOfScenario', () => {
  const data = scenarioBuilder({ path: '/r' })
    .commit('a', { files: { 'a.txt': 'one\n' } })
    .commit('b', { files: { 'dir/ü space.txt': 'two\r\n' } })
    .build();

  it('reports HEAD, refs, index and tracked hashes like a repository', () => {
    const s = observableStateOfScenario(data);
    expect(s.head.kind).toBe('branch');
    expect(s.head.oid).toBe(Object.values(s.refs)[0]);
    expect(s.index).toEqual([
      `100644 ${sha1('one\n')} 0\ta.txt`,
      `100644 ${sha1('two\r\n')} 0\tdir/ü space.txt`,
    ]);
    expect(s.trackedHashes).toEqual({
      'a.txt': sha1('one\n'),
      'dir/ü space.txt': sha1('two\r\n'),
    });
  });

  it('uses the index and worktree overrides and file modes', () => {
    const enc = new TextEncoder();
    const s = observableStateOfScenario({
      ...data,
      index: { 'a.txt': enc.encode('staged\n') },
      worktreeFiles: { 'a.txt': enc.encode('dirty\n') },
      modes: { 'a.txt': '100755' },
    });
    expect(s.index).toEqual([`100755 ${sha1('staged\n')} 0\ta.txt`]);
    expect(s.trackedHashes).toEqual({ 'a.txt': sha1('dirty\n') });
  });

  it('takes the mode of a HEAD file from its "<commit>:<path>" key when the index is HEAD', () => {
    const head = data.refs.find((r) => r.isHead)?.oid ?? '';
    const s = observableStateOfScenario({ ...data, modes: { [`${head}:a.txt`]: '100755' } });
    expect(s.index[0]).toBe(`100755 ${sha1('one\n')} 0\ta.txt`);
    // A bare key still wins (an index override of the mode).
    const t = observableStateOfScenario({
      ...data,
      modes: { [`${head}:a.txt`]: '100755', 'a.txt': '120000' },
    });
    expect(t.index[0]).toBe(`120000 ${sha1('one\n')} 0\ta.txt`);
  });

  it('omits tracked files deleted from the worktree', () => {
    const enc = new TextEncoder();
    const s = observableStateOfScenario({
      ...data,
      index: { 'a.txt': enc.encode('x') },
      worktreeFiles: {},
    });
    expect(s.index).toHaveLength(1);
    expect(s.trackedHashes).toEqual({});
  });

  it('is unborn without a current branch and empty without files', () => {
    const s = observableStateOfScenario({ ...data, refs: [], commits: [], blobs: {} });
    expect(s).toEqual({ head: { kind: 'unborn' }, refs: {}, index: [], trackedHashes: {} });
  });

  it('is deterministic and does not mutate its input', () => {
    const before = JSON.stringify(data, (_k, v: unknown) => (v instanceof Uint8Array ? [...v] : v));
    expect(observableStateOfScenario(data)).toEqual(observableStateOfScenario(data));
    expect(JSON.stringify(data, (_k, v: unknown) => (v instanceof Uint8Array ? [...v] : v))).toBe(
      before,
    );
  });
});
