/**
 * Circuit breaker for hosting providers: after repeated transient failures (network errors,
 * 5xx, timeouts, rate limits) calls fail fast for a cool-down instead of hammering a provider
 * that is down, then one probe call decides whether to close again. Authentication and
 * validation errors are answers, not outages, and never trip it.
 */
import {
  type AppError,
  EventBus,
  err,
  type AsyncResult,
  type CallOptions,
  type Result,
} from '@git-averse/kernel';
import type { ClockPort } from '@git-averse/ports';

import { integrationError } from './internal/support.js';
import type { HostingProviderPort } from './ports.js';

/** `closed`: calls pass; `open`: calls fail fast; `halfOpen`: one probe call passes. */
export type CircuitState = 'closed' | 'open' | 'halfOpen';

/** Options of {@link CircuitBreaker}. */
export interface CircuitBreakerOptions {
  /** Consecutive transient failures that open the circuit (default 5). */
  readonly failureThreshold?: number;
  /** Cool-down before a probe is allowed (default 30 s); doubles per failed probe. */
  readonly resetTimeoutMs?: number;
  /** Longest cool-down (default 10 minutes). */
  readonly maxResetTimeoutMs?: number;
  /** Which errors count as failures (default {@link isTransientFailure}). */
  readonly isFailure?: (e: AppError) => boolean;
}

/** Events of a breaker. */
export interface CircuitEvents {
  'circuit.opened': { readonly name: string; readonly retryAt: number; readonly reason: string };
  'circuit.halfOpened': { readonly name: string };
  'circuit.closed': { readonly name: string };
}

/** Transient failures: retryable `Io`, `Timeout`, and rate limits. */
export function isTransientFailure(e: AppError): boolean {
  if (e.code === 'Timeout') return true;
  return e.code === 'Io' && (e.retryable || e.details['reason'] === 'rateLimited');
}

function retryAfterOf(e: AppError): number | undefined {
  const v = e.details['retryAfterMs'];
  return typeof v === 'number' && Number.isFinite(v) && v > 0 ? v : undefined;
}

/** A circuit breaker over `AsyncResult` calls. Time comes from the injected clock. */
export class CircuitBreaker {
  readonly name: string;
  readonly events = new EventBus<CircuitEvents>();
  readonly #clock: ClockPort;
  readonly #threshold: number;
  readonly #baseReset: number;
  readonly #maxReset: number;
  readonly #isFailure: (e: AppError) => boolean;
  #state: CircuitState = 'closed';
  #failures = 0;
  #openUntil = 0;
  #reset: number;
  #probing = false;

  constructor(name: string, clock: ClockPort, o: CircuitBreakerOptions = {}) {
    this.name = name;
    this.#clock = clock;
    this.#threshold = Math.max(1, Math.floor(o.failureThreshold ?? 5));
    this.#baseReset = Math.max(1, o.resetTimeoutMs ?? 30_000);
    this.#maxReset = Math.max(this.#baseReset, o.maxResetTimeoutMs ?? 600_000);
    this.#isFailure = o.isFailure ?? isTransientFailure;
    this.#reset = this.#baseReset;
  }

  /** The current state (an elapsed cool-down reads as `halfOpen`). */
  get state(): CircuitState {
    if (this.#state === 'open' && this.#clock.now() >= this.#openUntil) return 'halfOpen';
    return this.#state;
  }

  /** Consecutive failures counted while closed. */
  get failures(): number {
    return this.#failures;
  }

  /**
   * Runs `fn` unless the circuit is open.
   *
   * @returns `fn`'s result; Err with `Io` (`retryable`, `details.reason: 'circuitOpen'`,
   * `details.retryAfterMs`) while open or while another probe is running.
   */
  async run<T>(fn: () => AsyncResult<T>): AsyncResult<T> {
    const now = this.#clock.now();
    if (this.#state === 'open') {
      if (now < this.#openUntil || this.#probing) return this.#openError(now);
      this.#state = 'halfOpen';
      this.#emit('circuit.halfOpened', { name: this.name });
    }
    if (this.#state === 'halfOpen') {
      if (this.#probing) return this.#openError(now);
      this.#probing = true;
    }
    const wasProbe = this.#state === 'halfOpen';
    let r: Result<T>;
    try {
      r = await fn();
    } finally {
      if (wasProbe) this.#probing = false;
    }
    this.#record(r, wasProbe);
    return r;
  }

  /** Forces the circuit closed (after the user fixed a setting, for example). */
  reset(): void {
    const was = this.#state;
    this.#state = 'closed';
    this.#failures = 0;
    this.#reset = this.#baseReset;
    this.#probing = false;
    if (was !== 'closed') this.#emit('circuit.closed', { name: this.name });
  }

  #record<T>(r: Result<T>, wasProbe: boolean): void {
    if (r.ok || !this.#isFailure(r.error)) {
      // Cancellation says nothing about the provider: a probe that was cancelled re-opens
      // nothing and closes nothing.
      if (!r.ok && r.error.code === 'Cancelled') {
        if (wasProbe) this.#state = 'open';
        return;
      }
      this.#failures = 0;
      if (this.#state !== 'closed') {
        this.#state = 'closed';
        this.#reset = this.#baseReset;
        this.#emit('circuit.closed', { name: this.name });
      }
      return;
    }
    const retryAfter = retryAfterOf(r.error);
    const rateLimited = r.error.details['reason'] === 'rateLimited';
    if (wasProbe) {
      this.#reset = Math.min(this.#maxReset, this.#reset * 2);
      this.#open(retryAfter ?? this.#reset, 'probeFailed');
      return;
    }
    this.#failures++;
    if (rateLimited) {
      this.#open(retryAfter ?? this.#reset, 'rateLimited');
    } else if (this.#failures >= this.#threshold) {
      this.#open(retryAfter ?? this.#reset, 'failures');
    }
  }

  #open(ms: number, reason: string): void {
    this.#state = 'open';
    this.#openUntil = this.#clock.now() + ms;
    this.#emit('circuit.opened', { name: this.name, retryAt: this.#openUntil, reason });
  }

  #openError(now: number): Result<never> {
    const retryAfterMs = Math.max(0, this.#openUntil - now);
    return err(
      integrationError(
        'Io',
        'circuitOpen',
        'The hosting service {name} is not responding; retrying later.',
        { reason: 'circuitOpen', retryAfterMs, name: this.name },
        true,
      ),
    );
  }

  #emit<K extends keyof CircuitEvents>(k: K, e: CircuitEvents[K]): void {
    try {
      this.events.emit(k, e);
    } catch {
      // Listener defects must not break the call path; the bus has no logger of its own.
    }
  }
}

function guard<A extends unknown[], T>(
  breaker: CircuitBreaker,
  fn: (...args: A) => AsyncResult<T>,
): (...args: A) => AsyncResult<T> {
  return (...args: A) => breaker.run(() => fn(...args));
}

/**
 * Wraps every network call of `port` in `breaker` (Decorator). `id` and `matches` pass through.
 */
export function withCircuitBreaker(
  port: HostingProviderPort,
  breaker: CircuitBreaker,
): HostingProviderPort {
  const p = port;
  return {
    id: p.id,
    matches: (host) => p.matches(host),
    currentUser: guard(breaker, (o?: CallOptions) => p.currentUser(o)),
    repos: guard(breaker, (q: Parameters<typeof p.repos>[0], o?: CallOptions) => p.repos(q, o)),
    repo: guard(breaker, (id: Parameters<typeof p.repo>[0], o?: CallOptions) => p.repo(id, o)),
    forks: {
      list: guard(breaker, (...a: Parameters<typeof p.forks.list>) => p.forks.list(...a)),
      create: guard(breaker, (...a: Parameters<typeof p.forks.create>) => p.forks.create(...a)),
    },
    createRepo: guard(breaker, (...a: Parameters<typeof p.createRepo>) => p.createRepo(...a)),
    pullRequests: {
      list: guard(breaker, (...a: Parameters<typeof p.pullRequests.list>) =>
        p.pullRequests.list(...a),
      ),
      get: guard(breaker, (...a: Parameters<typeof p.pullRequests.get>) =>
        p.pullRequests.get(...a),
      ),
      create: guard(breaker, (...a: Parameters<typeof p.pullRequests.create>) =>
        p.pullRequests.create(...a),
      ),
      merge: guard(breaker, (...a: Parameters<typeof p.pullRequests.merge>) =>
        p.pullRequests.merge(...a),
      ),
      review: guard(breaker, (...a: Parameters<typeof p.pullRequests.review>) =>
        p.pullRequests.review(...a),
      ),
      diff: guard(breaker, (...a: Parameters<typeof p.pullRequests.diff>) =>
        p.pullRequests.diff(...a),
      ),
    },
    issues: {
      list: guard(breaker, (...a: Parameters<typeof p.issues.list>) => p.issues.list(...a)),
      get: guard(breaker, (...a: Parameters<typeof p.issues.get>) => p.issues.get(...a)),
      create: guard(breaker, (...a: Parameters<typeof p.issues.create>) => p.issues.create(...a)),
      update: guard(breaker, (...a: Parameters<typeof p.issues.update>) => p.issues.update(...a)),
    },
    ciStatus: guard(breaker, (...a: Parameters<typeof p.ciStatus>) => p.ciStatus(...a)),
    templates: guard(breaker, (...a: Parameters<typeof p.templates>) => p.templates(...a)),
    uploadSshKey: guard(breaker, (...a: Parameters<typeof p.uploadSshKey>) => p.uploadSshKey(...a)),
  };
}

/** Whether `e` is the fail-fast error of an open circuit. */
export function isCircuitOpen(e: AppError): boolean {
  return e.code === 'Io' && e.details['reason'] === 'circuitOpen';
}
