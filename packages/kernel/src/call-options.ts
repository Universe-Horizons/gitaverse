/**
 * Cross-cutting call conventions: options every async public method accepts, release handles
 * and the minimal timer abstraction the kernel needs.
 */

/** Scheduling class, highest first (architecture.md §9.2). */
export type Priority = 'interactive' | 'visible' | 'background' | 'maintenance';

/** Last parameter of every async public method (coding-standards §6). */
export interface CallOptions {
  readonly signal?: AbortSignal;
  readonly priority?: Priority;
  readonly timeoutMs?: number;
  readonly correlationId?: string;
}

/**
 * An explicit release handle (used instead of `using` / `Symbol.dispose`, which Node 18 lacks).
 * `release()` is idempotent and never throws.
 */
export interface Release {
  release(): void;
}

/**
 * The clock surface the kernel depends on. `ClockPort` (ports) extends it; tests use a fake.
 * `now()` is in milliseconds and must be monotonic non-decreasing for budget computations.
 */
export interface TimerSource {
  now(): number;
  setTimeout(fn: () => void, ms: number): Release;
}
