import type { Release, TimerSource } from '@git-averse/kernel';

/** Lets every pending promise callback run, by waiting for one real macrotask turn. */
export function flushMicrotasks(): Promise<void> {
  return new Promise<void>((resolve) => {
    setImmediate(resolve);
  });
}

/** Waits `ms` real milliseconds (only used when a fake has no clock injected). */
export function realDelay(ms: number): Promise<void> {
  return new Promise<void>((resolve) => {
    setTimeout(resolve, ms);
  });
}

/**
 * Waits `ms` on `timers` (a `FakeClock` in most tests) or, without one, in real time. The
 * returned `release` cancels the wait (the promise then never settles).
 */
export function sleep(
  timers: TimerSource | undefined,
  ms: number,
): { readonly done: Promise<void> } & Release {
  if (timers === undefined) {
    let handle: ReturnType<typeof setTimeout> | undefined;
    const done = new Promise<void>((resolve) => {
      handle = setTimeout(resolve, ms);
    });
    return {
      done,
      release: () => {
        if (handle !== undefined) clearTimeout(handle);
      },
    };
  }
  let timer: Release | undefined;
  const done = new Promise<void>((resolve) => {
    timer = timers.setTimeout(resolve, ms);
  });
  return { done, release: () => timer?.release() };
}
