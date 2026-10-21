/** Read-validate-mutate-write of a small JSON document with optimistic concurrency. */
import type { z } from 'zod';

import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import type { DocumentStorePort } from '@git-averse/ports';

import { integrationFail } from './support.js';

/** Optimistic-concurrency attempts before `Stale` is returned. */
export const maxWriteAttempts = 5;

/** A loaded document: its validated value and the version to write against. */
export interface Loaded<T> {
  readonly value: T;
  readonly version: number | null;
}

/** Reads `name`; a missing document is `empty`. Invalid data is `ParseError`. */
export async function loadDocument<T>(
  store: DocumentStorePort,
  name: string,
  schema: z.ZodType<T, z.ZodTypeDef, unknown>,
  empty: () => T,
  o?: CallOptions,
): AsyncResult<Loaded<T>> {
  const r = await store.read(name, o);
  if (!r.ok) return r;
  if (r.value === null) return ok({ value: empty(), version: null });
  const parsed = schema.safeParse(r.value.doc);
  if (!parsed.success) {
    return integrationFail('ParseError', 'documentInvalid', 'The stored {name} data is invalid.', {
      name,
      issues: parsed.error.issues.slice(0, 5).map((i) => `${i.path.join('.')}: ${i.message}`),
    });
  }
  return ok({ value: parsed.data, version: r.value.version });
}

/**
 * Applies `mutate` to the current document and writes it, retrying on `Stale` (another writer
 * won) with the fresh document. `mutate` returns the new document and a result, or an Err that
 * aborts without writing.
 */
export async function updateDocument<T, R>(
  store: DocumentStorePort,
  name: string,
  schema: z.ZodType<T, z.ZodTypeDef, unknown>,
  empty: () => T,
  mutate: (current: T) => Result<{ readonly next: T; readonly result: R }>,
  o?: CallOptions,
): AsyncResult<R> {
  for (let attempt = 1; ; attempt++) {
    const loaded = await loadDocument(store, name, schema, empty, o);
    if (!loaded.ok) return loaded;
    const m = mutate(loaded.value.value);
    if (!m.ok) return m;
    const w = await store.write(name, m.value.next, loaded.value.version, o);
    if (w.ok) return ok(m.value.result);
    if (w.error.code !== 'Stale' || attempt >= maxWriteAttempts) return w;
  }
}
