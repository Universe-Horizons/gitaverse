/**
 * Golden-file helpers (ADR-0003 layer G). Corpora live next to the test file:
 *
 *   <test dir>/__golden__/git-<version>/<name>.input          raw bytes git wrote
 *   <test dir>/__golden__/git-<version>/<name>.expected.json  what the parser must produce
 *
 * With `GOLDEN_RECORD=1` (`npm run golden:record`) inputs are produced and expectations written;
 * otherwise both are read and compared. The version folder is `opts.gitVersion`, else
 * `GIT_AVERSE_GOLDEN_GIT_VERSION`, else (recording) the version of the git under test
 * (`GIT_AVERSE_TEST_GIT` or `git` on PATH) or (verifying) the newest folder present.
 */
import { execFileSync } from 'node:child_process';
import { existsSync, mkdirSync, readdirSync, readFileSync, writeFileSync } from 'node:fs';
import { dirname, join } from 'node:path';

import { expect } from 'vitest';

import { decodeStrict, toHex } from '../internal/bytes.js';

/** Options of the golden helpers. */
export interface GoldenOptions {
  /** Golden root directory (absolute); default `__golden__` next to the running test file. */
  readonly dir?: string;
  /** Version folder suffix (`2.43.0` → `git-2.43.0`). */
  readonly gitVersion?: string;
}

const namePattern = /^[A-Za-z0-9._-]+(\/[A-Za-z0-9._-]+)*$/;

/** True when golden files are being (re-)recorded (`GOLDEN_RECORD=1`). */
export function isRecordingGolden(): boolean {
  return process.env['GOLDEN_RECORD'] === '1';
}

function goldenRoot(opts: GoldenOptions): string {
  if (opts.dir !== undefined) return opts.dir;
  const testPath = expect.getState().testPath;
  if (testPath === undefined) {
    throw new Error('golden helpers need a running Vitest test (or an explicit `dir`)');
  }
  return join(dirname(testPath), '__golden__');
}

function compareVersions(a: string, b: string): number {
  const pa = a.split(/[.-]/).map((x) => Number.parseInt(x, 10));
  const pb = b.split(/[.-]/).map((x) => Number.parseInt(x, 10));
  for (let i = 0; i < Math.max(pa.length, pb.length); i++) {
    const d = (Number.isNaN(pa[i]) ? 0 : (pa[i] ?? 0)) - (Number.isNaN(pb[i]) ? 0 : (pb[i] ?? 0));
    if (d !== 0) return d;
  }
  return a < b ? -1 : a > b ? 1 : 0;
}

/** Version of the git under test, from `git --version` (recording only). */
function probeGitVersion(): string {
  const executable = process.env['GIT_AVERSE_TEST_GIT'] ?? 'git';
  const out = execFileSync(executable, ['--version'], { encoding: 'utf8' });
  const m = /(\d+\.\d+\.\d+)/.exec(out);
  if (m?.[1] === undefined) throw new Error(`cannot parse git version from ${JSON.stringify(out)}`);
  return m[1];
}

function versionDir(root: string, opts: GoldenOptions, recording: boolean): string {
  const explicit = opts.gitVersion ?? process.env['GIT_AVERSE_GOLDEN_GIT_VERSION'];
  if (explicit !== undefined && explicit !== '') return join(root, `git-${explicit}`);
  if (recording) return join(root, `git-${probeGitVersion()}`);
  const versions = existsSync(root)
    ? readdirSync(root)
        .filter((d) => d.startsWith('git-'))
        .map((d) => d.slice(4))
        .sort(compareVersions)
    : [];
  const newest = versions[versions.length - 1];
  if (newest === undefined) {
    throw new Error(`no golden corpus in ${root}; record one with \`npm run golden:record\``);
  }
  return join(root, `git-${newest}`);
}

function checkName(name: string): void {
  if (!namePattern.test(name) || name.split('/').some((s) => s === '.' || s === '..')) {
    throw new RangeError(`invalid golden name ${JSON.stringify(name)}`);
  }
}

/** Paths of the files of golden `name` under the resolved version folder. */
export function goldenPaths(
  name: string,
  opts: GoldenOptions = {},
): { readonly input: string; readonly expected: string } {
  checkName(name);
  const dir = versionDir(goldenRoot(opts), opts, isRecordingGolden());
  return { input: join(dir, `${name}.input`), expected: join(dir, `${name}.expected.json`) };
}

/**
 * The raw input of golden `name`: produced by `produce` and written when recording, read from
 * the corpus otherwise.
 *
 * @throws when not recording and the input file does not exist.
 */
export async function recordGolden(
  name: string,
  produce: () => Promise<Uint8Array>,
  opts: GoldenOptions = {},
): Promise<Uint8Array> {
  const { input } = goldenPaths(name, opts);
  if (isRecordingGolden()) {
    const bytes = await produce();
    mkdirSync(dirname(input), { recursive: true });
    writeFileSync(input, bytes);
    return bytes;
  }
  if (!existsSync(input)) {
    throw new Error(`golden input ${input} is missing; record it with \`npm run golden:record\``);
  }
  return new Uint8Array(readFileSync(input));
}

/**
 * Compares `actual` with `<name>.expected.json` (writing it when recording). Values are
 * normalised first (see {@link toGoldenJson}); a mismatch fails with Vitest's diff.
 */
export function verifyGolden(name: string, actual: unknown, opts: GoldenOptions = {}): void {
  const { expected } = goldenPaths(name, opts);
  const text = `${JSON.stringify(toGoldenJson(actual), null, 2)}\n`;
  if (isRecordingGolden()) {
    mkdirSync(dirname(expected), { recursive: true });
    writeFileSync(expected, text);
    return;
  }
  if (!existsSync(expected)) {
    throw new Error(
      `golden expectation ${expected} is missing; record it with \`npm run golden:record\``,
    );
  }
  const want: unknown = JSON.parse(readFileSync(expected, 'utf8'));
  const got: unknown = JSON.parse(text);
  expect(got, `golden ${name}`).toEqual(want);
}

/**
 * A JSON-safe, readable form of `value`: `Uint8Array` → `{ $utf8 }` (valid UTF-8) or
 * `{ $hex }`; other typed arrays → `{ $typed, values }`; `Map` → `{ $map: [[k, v]] }`;
 * `Set` → `{ $set: [...] }`; `bigint` → `{ $bigint }`; `undefined` object fields are dropped
 * (as JSON does) and `undefined` array items become `null`.
 */
export function toGoldenJson(value: unknown): unknown {
  if (value === null || typeof value === 'string' || typeof value === 'boolean') return value;
  if (typeof value === 'number') return Number.isFinite(value) ? value : { $number: String(value) };
  if (typeof value === 'bigint') return { $bigint: value.toString() };
  if (value === undefined || typeof value === 'function' || typeof value === 'symbol') {
    return undefined;
  }
  if (value instanceof Uint8Array) {
    const text = decodeStrict(value);
    return text === undefined ? { $hex: toHex(value) } : { $utf8: text };
  }
  if (value instanceof DataView) {
    return { $hex: toHex(new Uint8Array(value.buffer, value.byteOffset, value.byteLength)) };
  }
  if (ArrayBuffer.isView(value)) {
    // Every ArrayBufferView except DataView (handled above) is a typed array of numbers/bigints.
    const typed = value as unknown as ArrayLike<number | bigint>;
    const values = Array.from(typed, (x) => toGoldenJson(x));
    return { $typed: value.constructor.name, values };
  }
  if (Array.isArray(value)) return value.map((v) => toGoldenJson(v) ?? null);
  if (value instanceof Map) {
    return { $map: [...value.entries()].map(([k, v]) => [toGoldenJson(k), toGoldenJson(v)]) };
  }
  if (value instanceof Set) return { $set: [...value].map((v) => toGoldenJson(v)) };
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    const j = toGoldenJson(v);
    if (j !== undefined) out[k] = j;
  }
  return out;
}
