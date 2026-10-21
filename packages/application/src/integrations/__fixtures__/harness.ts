/** Unit-test harness: a fake hosting world wired to a real registry and account service. */
import { secret, type Secret } from '@git-averse/kernel';
import {
  FakeClock,
  FakeHttpClient,
  InMemoryDocumentStore,
  RecordingLogger,
} from '@git-averse/testing';

import { AccountService } from '../accounts.js';
import type { CircuitBreakerOptions } from '../circuit-breaker.js';
import type { OAuthEndpoints } from '../ports.js';
import { ProviderRegistry } from '../registry.js';

import { FakeHostingWorld, fakeProviderFactory } from './fake-hosting.js';
import { MemoryCredentialStore } from './fakes.js';

/** Obviously fake tokens. */
export const annToken: Secret = secret('fake-token-ann-0001');
export const bobToken: Secret = secret('fake-token-bob-0002');

/** The harness. */
export interface Harness {
  readonly world: FakeHostingWorld;
  readonly factory: ReturnType<typeof fakeProviderFactory>;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly store: InMemoryDocumentStore;
  readonly tokens: MemoryCredentialStore;
  readonly http: FakeHttpClient;
  readonly registry: ProviderRegistry;
  readonly accounts: AccountService;
}

/** Options of {@link harness}. */
export interface HarnessOptions {
  readonly host?: string;
  readonly oauth?: OAuthEndpoints;
  readonly breaker?: CircuitBreakerOptions;
}

/** A world on `fake.example` with users ann and bob and repo acme/app. */
export function harness(o: HarnessOptions = {}): Harness {
  const world = new FakeHostingWorld(o.host ?? 'fake.example');
  world.addUser('ann', annToken, 'Ann A').addUser('bob', bobToken);
  world.addRepo('acme', 'app');
  const factory = fakeProviderFactory(world, o.oauth === undefined ? {} : { oauth: o.oauth });
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const store = new InMemoryDocumentStore();
  const tokens = new MemoryCredentialStore();
  const http = new FakeHttpClient();
  const late: { accounts?: AccountService } = {};
  const registry = new ProviderRegistry({
    http,
    clock,
    logger,
    token: (a, co) => {
      if (late.accounts === undefined) throw new Error('harness not ready');
      return late.accounts.token(a, co);
    },
    ...(o.breaker === undefined ? {} : { breaker: o.breaker }),
  });
  registry.register(factory);
  const accounts = new AccountService({ store, tokens, registry, clock, logger });
  late.accounts = accounts;
  return { world, factory, clock, logger, store, tokens, http, registry, accounts };
}
