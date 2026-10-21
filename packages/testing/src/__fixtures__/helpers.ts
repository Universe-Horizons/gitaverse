/** Helpers shared by this package's own tests. */
import type { Result } from '@git-averse/kernel';

import { concatBytes } from '../internal/bytes.js';

/** The value of an `Ok`; throws (failing the test) with the error of an `Err`. */
export function unwrapOk<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got Err(${r.error.code}): ${r.error.message.fallback}`);
  return r.value;
}

/** The error code of an `Err`; throws for an `Ok`. */
export function errCode<T>(r: Result<T>): string {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error.code;
}

/** Every chunk of a byte stream, concatenated. */
export async function collect(stream: AsyncIterable<Uint8Array>): Promise<Uint8Array> {
  const parts: Uint8Array[] = [];
  for await (const c of stream) parts.push(c);
  return concatBytes(parts);
}

/** A byte stream decoded as UTF-8. */
export async function collectText(stream: AsyncIterable<Uint8Array>): Promise<string> {
  return new TextDecoder().decode(await collect(stream));
}

/** Every item of an async iterable. */
export async function drain<T>(items: AsyncIterable<T>): Promise<T[]> {
  const out: T[] = [];
  for await (const x of items) out.push(x);
  return out;
}

/** Lets pending promise callbacks run (one real macrotask turn). */
export function tick(): Promise<void> {
  return new Promise((resolve) => {
    setImmediate(resolve);
  });
}
