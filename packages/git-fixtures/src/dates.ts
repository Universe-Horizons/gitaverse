/**
 * Counter-based dates. Every object a fixture creates gets the next date of a monotonic sequence
 * so object ids never depend on the wall clock.
 */

/** 2024-01-01T00:00:00Z in epoch seconds: the start of every sequence. */
export const FIXTURE_EPOCH_SECONDS = 1_704_067_200;

/** Distance between two consecutive dates. */
export const FIXTURE_DATE_STEP_SECONDS = 60;

const pad = (n: number, width = 2): string => String(n).padStart(width, '0');

/** Formats epoch seconds as `YYYY-MM-DDTHH:MM:SS+0000` (ISO 8601, fixed UTC offset). */
export function formatFixtureDate(epochSeconds: number): string {
  const d = new Date(epochSeconds * 1000);
  const date = `${pad(d.getUTCFullYear(), 4)}-${pad(d.getUTCMonth() + 1)}-${pad(d.getUTCDate())}`;
  const time = `${pad(d.getUTCHours())}:${pad(d.getUTCMinutes())}:${pad(d.getUTCSeconds())}`;
  return `${date}T${time}+0000`;
}

/** A restartable date counter. */
export class DateSequence {
  #next: number;

  constructor(startSeconds: number = FIXTURE_EPOCH_SECONDS) {
    this.#next = startSeconds;
  }

  /** Returns the current date and advances the counter by one step. */
  next(): string {
    const value = formatFixtureDate(this.#next);
    this.#next += FIXTURE_DATE_STEP_SECONDS;
    return value;
  }

  /** The date `next()` would return, without advancing. */
  peek(): string {
    return formatFixtureDate(this.#next);
  }
}
