import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import {
  goldenPaths,
  isRecordingGolden,
  recordGolden,
  toGoldenJson,
  verifyGolden,
} from './golden.js';

let dir: string;

beforeEach(() => {
  dir = mkdtempSync(join(tmpdir(), 'golden test '));
  vi.stubEnv('GOLDEN_RECORD', '');
  vi.stubEnv('GIT_AVERSE_GOLDEN_GIT_VERSION', '');
});

afterEach(() => {
  vi.unstubAllEnvs();
  rmSync(dir, { recursive: true, force: true });
});

describe('golden helpers', () => {
  it('records input and expectation with GOLDEN_RECORD=1, then verifies them', async () => {
    vi.stubEnv('GOLDEN_RECORD', '1');
    expect(isRecordingGolden()).toBe(true);
    const bytes = await recordGolden(
      'status/basic',
      () => Promise.resolve(new Uint8Array([1, 0, 255])),
      {
        dir,
        gitVersion: '2.43.0',
      },
    );
    expect(bytes).toEqual(new Uint8Array([1, 0, 255]));
    verifyGolden('status/basic', { entries: [{ path: 'a b' }] }, { dir, gitVersion: '2.43.0' });
    const paths = goldenPaths('status/basic', { dir, gitVersion: '2.43.0' });
    expect(paths.input).toBe(join(dir, 'git-2.43.0', 'status', 'basic.input'));
    expect(readFileSync(paths.expected, 'utf8')).toBe(
      '{\n  "entries": [\n    {\n      "path": "a b"\n    }\n  ]\n}\n',
    );

    vi.stubEnv('GOLDEN_RECORD', '');
    let produced = false;
    const replay = await recordGolden(
      'status/basic',
      () => {
        produced = true;
        return Promise.resolve(new Uint8Array());
      },
      { dir, gitVersion: '2.43.0' },
    );
    expect(produced).toBe(false);
    expect(replay).toEqual(new Uint8Array([1, 0, 255]));
    verifyGolden('status/basic', { entries: [{ path: 'a b' }] }, { dir, gitVersion: '2.43.0' });
    expect(() => {
      verifyGolden(
        'status/basic',
        { entries: [{ path: 'changed' }] },
        { dir, gitVersion: '2.43.0' },
      );
    }).toThrow(/golden status\/basic/);
  });

  it('verifies against the newest version folder by default (numeric order)', () => {
    for (const v of ['2.9.0', '2.43.0', '2.39.1']) {
      mkdirSync(join(dir, `git-${v}`), { recursive: true });
      writeFileSync(join(dir, `git-${v}`, 'x.expected.json'), JSON.stringify({ v }));
    }
    verifyGolden('x', { v: '2.43.0' }, { dir });
    expect(goldenPaths('x', { dir }).expected).toBe(join(dir, 'git-2.43.0', 'x.expected.json'));
  });

  it('GIT_AVERSE_GOLDEN_GIT_VERSION selects the folder', () => {
    vi.stubEnv('GIT_AVERSE_GOLDEN_GIT_VERSION', '2.39.0');
    expect(goldenPaths('x', { dir }).input).toBe(join(dir, 'git-2.39.0', 'x.input'));
  });

  it('records into the version of the git under test when none is given', async () => {
    vi.stubEnv('GOLDEN_RECORD', '1');
    await recordGolden('probe', () => Promise.resolve(new Uint8Array([1])), { dir });
    expect(goldenPaths('probe', { dir }).input).toMatch(/git-\d+\.\d+\.\d+[\\/]probe\.input$/);
  });

  it('defaults to __golden__ next to the running test file', () => {
    vi.stubEnv('GIT_AVERSE_GOLDEN_GIT_VERSION', '1.0.0');
    expect(goldenPaths('n').input).toBe(
      join(dirname(fileURLToPath(import.meta.url)), '__golden__', 'git-1.0.0', 'n.input'),
    );
  });

  it('fails clearly when the corpus or a file is missing', async () => {
    await expect(
      recordGolden('nope', () => Promise.resolve(new Uint8Array()), { dir }),
    ).rejects.toThrow(/no golden corpus/);
    mkdirSync(join(dir, 'git-2.43.0'));
    await expect(
      recordGolden('nope', () => Promise.resolve(new Uint8Array()), { dir }),
    ).rejects.toThrow(/golden input .* is missing/);
    expect(() => {
      verifyGolden('nope', {}, { dir });
    }).toThrow(/golden expectation .* is missing/);
  });

  it('rejects unsafe names', () => {
    for (const bad of ['../x', 'a/../b', '/abs', 'sp ace', '', 'a//b', 'a\\b']) {
      expect(() => goldenPaths(bad, { dir, gitVersion: '1' }), bad).toThrow(RangeError);
    }
    expect(() => goldenPaths('ok/name-1.v2', { dir, gitVersion: '1' })).not.toThrow();
  });
});

describe('toGoldenJson', () => {
  it('renders bytes as UTF-8 text or hex', () => {
    expect(toGoldenJson(new TextEncoder().encode('héllo'))).toEqual({ $utf8: 'héllo' });
    expect(toGoldenJson(new Uint8Array([0xff, 0x00]))).toEqual({ $hex: 'ff00' });
    expect(toGoldenJson(new DataView(new Uint8Array([1, 2]).buffer))).toEqual({ $hex: '0102' });
  });

  it('renders other typed arrays, maps, sets, bigints and special numbers', () => {
    expect(toGoldenJson(new Uint32Array([1, 2]))).toEqual({
      $typed: 'Uint32Array',
      values: [1, 2],
    });
    expect(toGoldenJson(new BigInt64Array([3n]))).toEqual({
      $typed: 'BigInt64Array',
      values: [{ $bigint: '3' }],
    });
    expect(toGoldenJson(new Map([['k', new Set([1])]]))).toEqual({ $map: [['k', { $set: [1] }]] });
    expect(toGoldenJson(Number.NaN)).toEqual({ $number: 'NaN' });
    expect(toGoldenJson(Number.POSITIVE_INFINITY)).toEqual({ $number: 'Infinity' });
  });

  it('drops undefined fields and nulls undefined array items, like JSON', () => {
    expect(toGoldenJson({ a: undefined, b: [undefined, 1], f: () => 1, s: Symbol('x') })).toEqual({
      b: [null, 1],
    });
    expect(toGoldenJson(undefined)).toBeUndefined();
    expect(toGoldenJson(null)).toBeNull();
    expect(toGoldenJson('s')).toBe('s');
    expect(toGoldenJson(true)).toBe(true);
  });
});
