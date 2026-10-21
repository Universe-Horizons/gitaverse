/** Test harness: a provider wired to `FakeAzure` through `FakeHttpClient` and an immediate clock. */
import { ok, secret, type Release } from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';
import { FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import type { HostedRepoId, HostingProviderPort, ProviderContext } from '../hosting-types.js';
import { createAzureProvider } from '../provider.js';
import type { RetryPolicy } from '../transport.js';

import { FakeAzure, fakeToken } from './fake-azure.js';

/** Timers fire on the next microtask turn; every requested delay is recorded. */
export class ImmediateClock implements ClockPort {
  readonly delays: number[] = [];
  #now = 1_700_000_000_000;
  now(): number {
    return this.#now;
  }
  monotonic(): number {
    return this.#now;
  }
  setTimeout(fn: () => void, ms: number): Release {
    this.delays.push(ms);
    this.#now += ms;
    let live = true;
    queueMicrotask(() => {
      if (live) fn();
    });
    return {
      release: () => {
        live = false;
      },
    };
  }
  setInterval(): Release {
    return { release: () => undefined };
  }
}

/** Timers never fire: a backoff or poll wait lasts until the call is cancelled. */
export class HangingClock extends ImmediateClock {
  override setTimeout(_fn: () => void, ms: number): Release {
    this.delays.push(ms);
    return { release: () => undefined };
  }
}

export const fastRetry: RetryPolicy = {
  maxRetries: 3,
  baseDelayMs: 100,
  maxDelayMs: 1000,
  maxRetryAfterMs: 5000,
};

export const repo: HostedRepoId = { host: 'dev.azure.com', owner: 'acme/Web', name: 'app' };

export interface Harness {
  readonly azure: FakeAzure;
  readonly http: FakeHttpClient;
  readonly clock: ClockPort;
  /** Delays requested through an `ImmediateClock`/`HangingClock` (empty for other clocks). */
  delays(): readonly number[];
  readonly logger: RecordingLogger;
  readonly provider: HostingProviderPort;
  /** A provider with another token (`null`: anonymous) or base URL. */
  make(opts?: {
    token?: string | null;
    baseUrl?: string;
    host?: string;
    retry?: RetryPolicy;
    clock?: ClockPort;
  }): HostingProviderPort;
}

export function makeHarness(opts: { clock?: ClockPort; retry?: RetryPolicy } = {}): Harness {
  const azure = new FakeAzure();
  const http = new FakeHttpClient();
  http.route(() => true, azure.handler);
  const clock = opts.clock ?? new ImmediateClock();
  const logger = new RecordingLogger();
  const make: Harness['make'] = (o = {}) => {
    const token = o.token === undefined ? fakeToken : o.token;
    const ctx: ProviderContext = {
      http,
      clock: o.clock ?? clock,
      logger,
      host: o.host ?? 'dev.azure.com',
      ...(o.baseUrl === undefined ? {} : { baseUrl: o.baseUrl }),
      token: () => Promise.resolve(ok(token === null ? null : secret(token))),
    };
    return createAzureProvider(ctx, { retry: o.retry ?? opts.retry ?? fastRetry });
  };
  const delays = (): readonly number[] => (clock instanceof ImmediateClock ? clock.delays : []);
  return { azure, http, clock, delays, logger, provider: make(), make };
}

/** The value of an Ok result; fails the test with the error otherwise. */
export function must<T>(
  r: { ok: true; value: T } | { ok: false; error: { code: string; message: { fallback: string } } },
): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}
