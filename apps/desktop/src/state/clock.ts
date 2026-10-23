/** Time source and timers, injected so tests can drive simulated operations deterministically. */
export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  setInterval(fn: () => void, ms: number): unknown;
  clearInterval(handle: unknown): void;
}

export const browserClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => window.setTimeout(fn, ms),
  setInterval: (fn, ms) => window.setInterval(fn, ms),
  clearInterval: (handle) => {
    // Handles always come from setInterval above (numbers in the browser).
    if (typeof handle === 'number') window.clearInterval(handle);
  },
};
