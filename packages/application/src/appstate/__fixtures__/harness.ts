/** Shared test setup for the app-state tests. */
import { FakeClock, InMemoryDocumentStore, RecordingLogger } from '@git-averse/testing';

import { AppStateService } from '../service.js';

export interface Harness {
  readonly store: InMemoryDocumentStore;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly service: AppStateService;
}

export function harness(store = new InMemoryDocumentStore(), clock = new FakeClock()): Harness {
  const logger = new RecordingLogger();
  return { store, clock, logger, service: new AppStateService(store, clock, logger) };
}

/** Lets queued microtasks (store watch callbacks, serialised queue steps) settle. */
export async function settle(): Promise<void> {
  for (let i = 0; i < 20; i++) await Promise.resolve();
  await new Promise<void>((resolve) => setImmediate(resolve));
}

/** Unwraps an Ok in a test. */
export function value<T>(r: {
  readonly ok: boolean;
  readonly value?: T;
  readonly error?: unknown;
}): T {
  if (!r.ok) throw new Error(`expected Ok, got ${JSON.stringify(r.error)}`);
  return r.value as T; // checked ok above
}
