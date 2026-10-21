/** Shared setup for the settings tests. */
import { err, ok, AppError, type AsyncResult } from '@git-averse/kernel';
import type { Platform } from '@git-averse/ports';
import { FakeClock, InMemoryDocumentStore, RecordingLogger } from '@git-averse/testing';

import type { OpenTab } from '../../appstate/index.js';
import type { GlobalGitConfig } from '../global-git-config.js';
import type { TabsStore } from '../profile-service.js';
import { SettingsService } from '../settings-service.js';

export interface SettingsHarness {
  readonly store: InMemoryDocumentStore;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly settings: SettingsService;
}

export function settingsHarness(
  opts: {
    store?: InMemoryDocumentStore;
    clock?: FakeClock;
    platform?: Platform;
    knownCommands?: () => Iterable<string>;
  } = {},
): SettingsHarness {
  const store = opts.store ?? new InMemoryDocumentStore();
  const clock = opts.clock ?? new FakeClock();
  const logger = new RecordingLogger();
  const settings = new SettingsService({
    store,
    clock,
    logger,
    platform: opts.platform ?? 'linux',
    ...(opts.knownCommands === undefined ? {} : { knownCommands: opts.knownCommands }),
  });
  return { store, clock, logger, settings };
}

/** Lets queued microtasks (store watch callbacks, serialised queue steps) settle. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 30; i++) await Promise.resolve();
  await new Promise<void>((resolve) => setImmediate(resolve));
}

/** Unwraps an Ok. */
export function value<T>(r: {
  readonly ok: boolean;
  readonly value?: T;
  readonly error?: unknown;
}): T {
  if (!r.ok) throw new Error(`expected Ok, got ${JSON.stringify(r.error)}`);
  return r.value as T; // checked ok above
}

/** The error code of an Err, or `undefined` for an Ok. */
export function errorCode(r: {
  readonly ok: boolean;
  readonly error?: { readonly code: string };
}): string | undefined {
  return r.ok ? undefined : r.error?.code;
}

/** In-memory `TabsStore` with failure injection. */
export class FakeTabs implements TabsStore {
  tabs: readonly OpenTab[];
  failSet: AppError | undefined;
  setCalls = 0;

  constructor(tabs: readonly OpenTab[] = []) {
    this.tabs = tabs;
  }

  list(): readonly OpenTab[] {
    return this.tabs;
  }

  set(tabs: readonly OpenTab[]): AsyncResult<void> {
    this.setCalls++;
    if (this.failSet !== undefined) return Promise.resolve(err(this.failSet));
    this.tabs = tabs.map((t, order) => ({ ...t, order }));
    return Promise.resolve(ok(undefined));
  }
}

/** In-memory global git config with failure injection. */
export class FakeGitConfig implements GlobalGitConfig {
  readonly values = new Map<string, string>();
  readonly log: string[] = [];
  failOn: { readonly op: 'get' | 'set' | 'unset'; readonly key: string } | undefined;

  constructor(initial: Readonly<Record<string, string>> = {}) {
    for (const [k, v] of Object.entries(initial)) this.values.set(k, v);
  }

  #maybeFail(op: 'get' | 'set' | 'unset', key: string): AppError | undefined {
    if (this.failOn?.op === op && this.failOn.key === key) {
      return AppError.create({
        code: 'Io',
        message: { key: 'test.io', fallback: 'config locked' },
      });
    }
    return undefined;
  }

  get(key: string): AsyncResult<string | null> {
    const e = this.#maybeFail('get', key);
    return Promise.resolve(e === undefined ? ok(this.values.get(key) ?? null) : err(e));
  }

  set(key: string, value: string): AsyncResult<void> {
    const e = this.#maybeFail('set', key);
    if (e !== undefined) return Promise.resolve(err(e));
    this.log.push(`set ${key}`);
    this.values.set(key, value);
    return Promise.resolve(ok(undefined));
  }

  unset(key: string): AsyncResult<void> {
    const e = this.#maybeFail('unset', key);
    if (e !== undefined) return Promise.resolve(err(e));
    this.log.push(`unset ${key}`);
    this.values.delete(key);
    return Promise.resolve(ok(undefined));
  }
}
