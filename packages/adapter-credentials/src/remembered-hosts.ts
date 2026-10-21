/**
 * The list of hosts a credential was approved for, persisted so `forgetAll` still works after a
 * restart. Only non-secret attributes are stored: never a password or token.
 */
import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { DocumentStorePort } from '@git-averse/ports';

import { abortedErr } from './abort.js';

/** Document name in the {@link DocumentStorePort}. */
export const REMEMBERED_HOSTS_DOCUMENT = 'credentials/remembered-hosts';

/** One remembered credential, without its secret. */
export interface RememberedHost {
  readonly protocol: string;
  readonly host: string;
  readonly path?: string;
  readonly username?: string;
}

const entryKey = (e: RememberedHost): string =>
  JSON.stringify([e.protocol, e.host, e.path ?? null, e.username ?? null]);

const MAX_ENTRIES = 10_000;
const MAX_RETRIES = 8;

const isRecord = (v: unknown): v is Record<string, unknown> => typeof v === 'object' && v !== null;

/** Reads the persisted document defensively: anything malformed is dropped, never thrown on. */
function parseEntries(doc: unknown): RememberedHost[] {
  if (!isRecord(doc)) return [];
  const raw = doc['entries'];
  if (!Array.isArray(raw)) return [];
  const seen = new Set<string>();
  const out: RememberedHost[] = [];
  for (const item of raw) {
    if (!isRecord(item)) continue;
    const { protocol, host, path, username } = item;
    if (typeof protocol !== 'string' || typeof host !== 'string' || protocol === '' || host === '')
      continue;
    const entry: RememberedHost = {
      protocol,
      host,
      ...(typeof path === 'string' && path !== '' ? { path } : {}),
      ...(typeof username === 'string' && username !== '' ? { username } : {}),
    };
    const key = entryKey(entry);
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(entry);
    if (out.length >= MAX_ENTRIES) break;
  }
  return out;
}

/**
 * Persisted remembered-hosts list. Changes are optimistic read-modify-write cycles retried on
 * `Stale`, so two processes adding hosts concurrently both win.
 */
export class RememberedHosts {
  readonly #store: DocumentStorePort;

  constructor(store: DocumentStorePort) {
    this.#store = store;
  }

  /** Every remembered entry, oldest first. */
  async list(o?: CallOptions): AsyncResult<readonly RememberedHost[]> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const read = await this.#store.read(REMEMBERED_HOSTS_DOCUMENT, o);
    if (!read.ok) return read;
    return ok(read.value === null ? [] : parseEntries(read.value.doc));
  }

  /** Adds `entry` (a duplicate is ignored). */
  add(entry: RememberedHost, o?: CallOptions): AsyncResult<void> {
    return this.#mutate((list) => {
      const key = entryKey(entry);
      return list.some((e) => entryKey(e) === key) ? list : [...list, entry];
    }, o);
  }

  /** Removes the entries matching `match` (all of them when it is a predicate that says so). */
  remove(match: (e: RememberedHost) => boolean, o?: CallOptions): AsyncResult<void> {
    return this.#mutate((list) => list.filter((e) => !match(e)), o);
  }

  /** Removes every entry. */
  clear(o?: CallOptions): AsyncResult<void> {
    return this.#mutate(() => [], o);
  }

  async #mutate(
    change: (list: readonly RememberedHost[]) => readonly RememberedHost[],
    o: CallOptions | undefined,
  ): AsyncResult<void> {
    for (let attempt = 0; attempt < MAX_RETRIES; attempt++) {
      const aborted = abortedErr(o?.signal);
      if (aborted !== undefined) return aborted;
      const read = await this.#store.read(REMEMBERED_HOSTS_DOCUMENT, o);
      if (!read.ok) return read;
      const before = read.value === null ? [] : parseEntries(read.value.doc);
      const after = change(before);
      const keysBefore = before.map(entryKey);
      const same =
        after.length === before.length && after.every((e, i) => entryKey(e) === keysBefore[i]);
      if (same && (read.value !== null || after.length === 0)) return ok(undefined);
      const written = await this.#store.write(
        REMEMBERED_HOSTS_DOCUMENT,
        { version: 1, entries: after },
        read.value?.version ?? null,
        o,
      );
      if (written.ok) return ok(undefined);
      if (written.error.code !== 'Stale') return written;
    }
    return err(
      AppError.create({
        code: 'Stale',
        message: {
          key: 'error.credentials.rememberedHostsBusy',
          fallback: 'The remembered hosts list keeps changing; try again.',
        },
      }),
    );
  }
}
