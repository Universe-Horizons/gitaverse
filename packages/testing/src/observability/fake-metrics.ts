/** {@link Metrics} that keeps every counter increment and histogram observation. */
import type { Counter, Histogram, Metrics, Tags } from '@git-averse/kernel';

interface Series {
  readonly name: string;
  readonly tags: Tags;
  count: number;
  readonly values: number[];
}

function keyOf(name: string, tags: Tags | undefined): string {
  const entries = Object.entries(tags ?? {}).sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  return `${name}|${JSON.stringify(entries)}`;
}

function tagsMatch(series: Tags, wanted: Tags | undefined): boolean {
  if (wanted === undefined) return true;
  return Object.entries(wanted).every(([k, v]) => series[k] === v);
}

/**
 * Instruments are cached by name and tags (tag order does not matter). Queries without tags
 * aggregate every series of a name; with tags they aggregate the series that carry those tags.
 */
export class FakeMetrics implements Metrics {
  readonly #counters = new Map<string, Series>();
  readonly #histograms = new Map<string, Series>();

  counter(name: string, tags?: Tags): Counter {
    const s = this.#series(this.#counters, name, tags);
    return {
      inc: (n = 1) => {
        s.count += n;
      },
    };
  }

  histogram(name: string, tags?: Tags): Histogram {
    const s = this.#series(this.#histograms, name, tags);
    return {
      observe: (value) => {
        s.values.push(value);
      },
    };
  }

  /** Sum of the counter series of `name` that carry `tags` (all series when absent). */
  counterValue(name: string, tags?: Tags): number {
    let total = 0;
    for (const s of this.#counters.values()) {
      if (s.name === name && tagsMatch(s.tags, tags)) total += s.count;
    }
    return total;
  }

  /** Observations of the histogram series of `name` that carry `tags`, in recording order per series. */
  histogramValues(name: string, tags?: Tags): readonly number[] {
    const out: number[] = [];
    for (const s of this.#histograms.values()) {
      if (s.name === name && tagsMatch(s.tags, tags)) out.push(...s.values);
    }
    return out;
  }

  /** Names of every instrument created so far. */
  get names(): readonly string[] {
    const set = new Set<string>();
    for (const s of this.#counters.values()) set.add(s.name);
    for (const s of this.#histograms.values()) set.add(s.name);
    return [...set].sort();
  }

  /** Forgets every value (instruments keep working). */
  reset(): void {
    for (const s of [...this.#counters.values(), ...this.#histograms.values()]) {
      s.count = 0;
      s.values.length = 0;
    }
  }

  #series(map: Map<string, Series>, name: string, tags: Tags | undefined): Series {
    const key = keyOf(name, tags);
    let s = map.get(key);
    if (s === undefined) {
      s = { name, tags: { ...(tags ?? {}) }, count: 0, values: [] };
      map.set(key, s);
    }
    return s;
  }
}
