/**
 * Metrics interface (counters and histograms); exporters live in adapters and `doctor`.
 */

/** Low-cardinality dimension values. */
export type Tags = Readonly<Record<string, string>>;

/** A monotonically increasing count. */
export interface Counter {
  /** Adds `n` (default 1). */
  inc(n?: number): void;
}

/** A distribution of observed values (durations in ms, sizes in bytes). */
export interface Histogram {
  observe(value: number): void;
}

/** Factory of instruments; implementations cache instruments by name and tags. */
export interface Metrics {
  counter(name: string, tags?: Tags): Counter;
  histogram(name: string, tags?: Tags): Histogram;
}

const noopCounter: Counter = Object.freeze({ inc: () => undefined });
const noopHistogram: Histogram = Object.freeze({ observe: () => undefined });

/** Null-object `Metrics`: every instrument discards its input. */
export const noopMetrics: Metrics = Object.freeze({
  counter: () => noopCounter,
  histogram: () => noopHistogram,
});
