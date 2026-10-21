/** Byte helpers for parser tests (test code only). */
import { expect } from 'vitest';

import { ok, type Result } from '@git-averse/kernel';

import type { StreamingParser } from '../index.js';

const encoder = new TextEncoder();

/** UTF-8 bytes of `text`. */
export function utf8(text: string): Uint8Array {
  return encoder.encode(text);
}

/** Concatenates strings (UTF-8) and raw byte arrays. */
export function bytes(...parts: readonly (string | Uint8Array | readonly number[])[]): Uint8Array {
  const arrays = parts.map((p) =>
    typeof p === 'string' ? utf8(p) : p instanceof Uint8Array ? p : Uint8Array.from(p),
  );
  const out = new Uint8Array(arrays.reduce((n, a) => n + a.length, 0));
  let at = 0;
  for (const a of arrays) {
    out.set(a, at);
    at += a.length;
  }
  return out;
}

/** `fields` each followed by NUL. */
export function nulTerminated(...fields: readonly (string | Uint8Array)[]): Uint8Array {
  return bytes(...fields.flatMap((f) => [f, [0]]));
}

/** Every byte as its own chunk. */
export function oneByteChunks(b: Uint8Array): Uint8Array[] {
  const out: Uint8Array[] = [];
  for (let i = 0; i < b.length; i++) out.push(b.slice(i, i + 1));
  return out;
}

/** Splits `b` at sorted cut points. */
export function splitAt(b: Uint8Array, cuts: readonly number[]): Uint8Array[] {
  const sorted = [...new Set(cuts)].filter((c) => c >= 0 && c <= b.length).sort((x, y) => x - y);
  const out: Uint8Array[] = [];
  let start = 0;
  for (const c of sorted) {
    out.push(b.slice(start, c));
    start = c;
  }
  out.push(b.slice(start));
  return out;
}

/** Unwraps an Ok result or fails the test with the error. */
export function unwrap<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${JSON.stringify(r.error)}`);
  return r.value;
}

/** Asserts an Err with code ParseError and returns its details. */
export function expectParseError<T>(
  r: Result<T>,
  reason?: RegExp | string,
): Record<string, unknown> {
  expect(r.ok).toBe(false);
  if (r.ok) throw new Error('unreachable');
  expect(r.error.code).toBe('ParseError');
  // Parse errors always carry a details record built by parseError().
  const details = r.error.details as Record<string, unknown>;
  if (reason !== undefined) expect(String(details['reason'])).toMatch(reason);
  return details;
}

export const OID_A = 'a'.repeat(40);
export const OID_B = 'b'.repeat(40);
export const OID_C = 'c'.repeat(40);
export const OID_D = 'd'.repeat(40);
export const OID_256 = 'e'.repeat(64);
export const ZERO_OID = '0'.repeat(40);

/** Feeds `chunks` to a fresh streaming parser and collects every record. */
export function feedChunks<T>(
  parser: StreamingParser<T>,
  chunks: readonly Uint8Array[],
): Result<T[]> {
  const out: T[] = [];
  for (const c of chunks) out.push(...parser.push(c));
  const tail = parser.end();
  if (!tail.ok) return tail;
  out.push(...tail.value);
  return ok(out);
}
