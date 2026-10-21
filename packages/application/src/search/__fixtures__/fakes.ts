/**
 * Fakes of the search tests: a scripted provider and entry builders.
 */
import {
  AppError,
  abortReason,
  deferred,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
  type Deferred,
  type Release,
} from '@git-averse/kernel';

import type { SearchEntry, SearchKind, SearchProvider, SearchSession } from '../types.js';

/** An entry of `kind`. */
export function entry(
  kind: SearchKind,
  id: string,
  extra: Partial<Omit<SearchEntry, 'kind' | 'id'>> = {},
): SearchEntry {
  return { kind, id, label: id, ...extra };
}

export interface FakeProviderOptions {
  readonly name: string;
  readonly kind: SearchKind;
  readonly scope?: 'global' | 'repo';
  readonly areas?: SearchProvider['areas'];
  readonly entries?: readonly SearchEntry[];
}

/** A provider whose entries, failures and timing the test controls. */
export class FakeProvider implements SearchProvider {
  readonly name: string;
  readonly kind: SearchKind;
  readonly scope: 'global' | 'repo';
  readonly areas: SearchProvider['areas'];
  entries: readonly SearchEntry[];
  /** Sessions `list` was called with, in order. */
  readonly calls: (SearchSession | undefined)[] = [];
  /** When set, `list` fails with this error. */
  failWith: AppError | undefined;
  /** When set, `list` throws this (a defect). */
  throwWith: Error | undefined;
  /** When set, `list` waits for it before answering (the entries are read after the wait). */
  gate: Deferred<undefined> | undefined;
  readonly #listeners = new Set<() => void>();
  /** Aborts seen by `list` while waiting at the gate. */
  aborted = 0;

  constructor(o: FakeProviderOptions) {
    this.name = o.name;
    this.kind = o.kind;
    this.scope = o.scope ?? 'global';
    this.areas = o.areas;
    this.entries = o.entries ?? [];
  }

  async list(
    session: SearchSession | undefined,
    o?: CallOptions,
  ): AsyncResult<readonly SearchEntry[]> {
    this.calls.push(session);
    if (this.throwWith !== undefined) throw this.throwWith;
    const gate = this.gate;
    if (gate !== undefined) {
      const signal = o?.signal;
      await new Promise<void>((resolve) => {
        void gate.promise.then(() => {
          resolve();
        });
        signal?.addEventListener('abort', () => {
          this.aborted++;
          resolve();
        });
      });
      if (signal?.aborted === true) return err(abortReason(signal));
    }
    if (this.failWith !== undefined) return err(this.failWith);
    return ok(this.entries);
  }

  subscribe(onChange: () => void): Release {
    this.#listeners.add(onChange);
    return { release: () => this.#listeners.delete(onChange) };
  }

  /** Number of active `subscribe` callbacks. */
  get listeners(): number {
    return this.#listeners.size;
  }

  /** Simulates a change of the provider's data. */
  fire(): void {
    for (const l of [...this.#listeners]) l();
  }
}

/** A promise gate. */
export function gate(): Deferred<undefined> {
  return deferred<undefined>();
}

/** A failing error for scripted failures. */
export function failure(): AppError {
  return AppError.create({ code: 'GitFailed', message: { key: 'test.fail', fallback: 'boom' } });
}
