/** Time port: the only source of time and timers outside adapters and tests (coding-standards §6). */
import type { Release, TimerSource } from '@git-averse/kernel';

/**
 * Wall clock, monotonic clock and timers.
 *
 * Timer callbacks must not throw; `Release.release()` cancels a pending timer and is idempotent.
 */
export interface ClockPort extends TimerSource {
  /**
   * Wall-clock milliseconds since the Unix epoch, used for timestamps. Adapters clamp it so it
   * never decreases within a process, which {@link TimerSource} requires for budgets.
   */
  now(): number;
  /** Monotonic milliseconds from an arbitrary origin, for measuring durations. */
  monotonic(): number;
  /** Runs `fn` once after `ms` milliseconds. */
  setTimeout(fn: () => void, ms: number): Release;
  /** Runs `fn` every `ms` milliseconds until released. */
  setInterval(fn: () => void, ms: number): Release;
}
