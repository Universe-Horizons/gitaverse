/**
 * Golden corpus I/O for the parser tests (test code only).
 *
 * Layout: `src/<parser dir>/__golden__/git-<version>/<case>.input` holds the raw bytes exactly as
 * git wrote them (temporary paths replaced by `/FIXTURE`), extra inputs of a case are
 * `<case>.<key>.input`, and `<case>.expected.json` holds the parsed records.
 */
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { mkdir, realpath, writeFile } from 'node:fs/promises';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import type { FormatCapabilities, GitVersion } from '../index.js';

/** `packages/git-cli-parsers/src`. */
export const SRC_DIR = join(dirname(fileURLToPath(import.meta.url)), '..');

/** Placeholder for the temporary root directory of a fixture environment. */
export const FIXTURE_ROOT = '/FIXTURE';

/** True when golden files are being re-recorded (`npm run golden:record`). */
export const recording = process.env['GOLDEN_RECORD'] === '1';

export type GoldenInputs = Readonly<Record<string, Uint8Array>>;

/** Capabilities of a git version, as the engine derives them. */
export function capsFor(version: GitVersion): FormatCapabilities {
  return {
    version,
    aheadBehindFormat: version.major > 2 || (version.major === 2 && version.minor >= 41),
  };
}

/** `2.43.0` -> GitVersion. */
export function versionFromFolder(folder: string): GitVersion {
  const m = /^git-(\d+)\.(\d+)\.(\d+)$/.exec(folder);
  if (m === null) throw new Error(`not a golden version folder: ${folder}`);
  return { major: Number(m[1]), minor: Number(m[2]), patch: Number(m[3]), raw: folder.slice(4) };
}

export function folderFor(version: GitVersion): string {
  return `git-${String(version.major)}.${String(version.minor)}.${String(version.patch)}`;
}

export function goldenDir(dir: string, folder: string): string {
  return join(SRC_DIR, dir, '__golden__', folder);
}

/** Version folders recorded for one parser directory. */
export function goldenFolders(dir: string): string[] {
  const base = join(SRC_DIR, dir, '__golden__');
  if (!existsSync(base)) return [];
  return readdirSync(base)
    .filter((f) => /^git-\d+\.\d+\.\d+$/.test(f))
    .sort();
}

function inputFile(name: string, key: string): string {
  return key === 'stdout' ? `${name}.input` : `${name}.${key}.input`;
}

export function readInputs(dir: string, folder: string, name: string): GoldenInputs | undefined {
  const base = goldenDir(dir, folder);
  const prefix = `${name}.`;
  if (!existsSync(join(base, `${name}.expected.json`))) return undefined;
  const out: Record<string, Uint8Array> = {};
  for (const f of readdirSync(base)) {
    if (!f.startsWith(prefix) || !f.endsWith('.input')) continue;
    const middle = f.slice(prefix.length, -'.input'.length);
    if (middle.includes('.')) continue;
    out[middle === '' ? 'stdout' : middle] = new Uint8Array(readFileSync(join(base, f)));
  }
  const main = join(base, `${name}.input`);
  if (existsSync(main)) out['stdout'] = new Uint8Array(readFileSync(main));
  return out;
}

export function readExpected(dir: string, folder: string, name: string): unknown {
  const text = readFileSync(join(goldenDir(dir, folder), `${name}.expected.json`), 'utf8');
  return JSON.parse(text) as unknown;
}

export async function writeGolden(
  dir: string,
  folder: string,
  name: string,
  inputs: GoldenInputs,
  expected: unknown,
): Promise<void> {
  const base = goldenDir(dir, folder);
  await mkdir(base, { recursive: true });
  for (const [key, bytes] of Object.entries(inputs)) {
    await writeFile(join(base, inputFile(name, key)), bytes);
  }
  await writeFile(
    join(base, `${name}.expected.json`),
    `${JSON.stringify(toGoldenJson(expected), null, 2)}\n`,
  );
}

function hex(bytes: Uint8Array): string {
  let s = '';
  for (const b of bytes) s += b.toString(16).padStart(2, '0');
  return s;
}

/**
 * Normalises a parsed value for JSON comparison: drops `undefined` members, renders a
 * `Uint8Array` as `{ hex }` and other typed arrays as plain number arrays.
 */
export function toGoldenJson(value: unknown): unknown {
  if (value instanceof Uint8Array) return { hex: hex(value) };
  if (ArrayBuffer.isView(value)) {
    // Every other typed array we produce (Uint32Array, Float64Array) is numeric.
    return Array.from(value as unknown as ArrayLike<number>);
  }
  if (Array.isArray(value)) return value.map(toGoldenJson);
  if (value !== null && typeof value === 'object') {
    const out: Record<string, unknown> = {};
    for (const [k, v] of Object.entries(value)) {
      if (v !== undefined) out[k] = toGoldenJson(v);
    }
    return out;
  }
  return value;
}

function replaceAll(bytes: Uint8Array, from: Uint8Array, to: Uint8Array): Uint8Array {
  if (from.length === 0) return bytes;
  const parts: number[] = [];
  let i = 0;
  while (i < bytes.length) {
    let match = i + from.length <= bytes.length;
    for (let k = 0; match && k < from.length; k++) {
      if (bytes[i + k] !== from[k]) match = false;
    }
    if (match) {
      for (const b of to) parts.push(b);
      i += from.length;
    } else {
      parts.push(bytes[i] ?? 0);
      i++;
    }
  }
  return Uint8Array.from(parts);
}

/** Replaces every occurrence of the fixture root (and its real path) with {@link FIXTURE_ROOT}. */
export async function normalizePaths(bytes: Uint8Array, root: string): Promise<Uint8Array> {
  const enc = new TextEncoder();
  const roots = [...new Set([root, await realpath(root)])].sort((a, b) => b.length - a.length);
  let out = bytes;
  for (const r of roots) out = replaceAll(out, enc.encode(r), enc.encode(FIXTURE_ROOT));
  return out;
}
