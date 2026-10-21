/**
 * Locale preferences (F-142): language resolution and date/time formatting from the
 * `locale.*` settings. Timestamps are numbers (milliseconds); no `Date` objects are created.
 */
import type { EnvPort } from '@git-averse/ports';

/** The date and time preferences. */
export interface LocalePreferences {
  /** `system` or a BCP 47 tag. */
  readonly language: string;
  readonly dateFormat: 'locale' | 'iso' | 'relative';
  readonly timeFormat: 'locale' | '12h' | '24h';
  readonly timeZone: 'local' | 'utc';
}

/** Fallback language when nothing else is known. */
export const FALLBACK_LANGUAGE = 'en';

/**
 * The language tag for `language`: a concrete tag is canonicalised; `system` reads
 * `LC_ALL`, `LC_MESSAGES` and `LANG` (`de_DE.UTF-8` becomes `de-DE`), ignoring `C` and `POSIX`.
 */
export function resolveLanguage(language: string, env: Pick<EnvPort, 'get'>): string {
  if (language !== 'system') return canonical(language) ?? FALLBACK_LANGUAGE;
  for (const name of ['LC_ALL', 'LC_MESSAGES', 'LANG']) {
    const raw = env.get(name);
    if (raw === undefined || raw === '' || raw === 'C' || raw === 'POSIX') continue;
    const tag = raw.split('.')[0]?.split('@')[0]?.replace(/_/g, '-') ?? '';
    const c = canonical(tag);
    if (c !== undefined) return c;
  }
  return FALLBACK_LANGUAGE;
}

function canonical(tag: string): string | undefined {
  try {
    return Intl.getCanonicalLocales(tag)[0];
  } catch {
    // Intl throws RangeError for a malformed tag; "no valid tag" is the answer here.
    return undefined;
  }
}

/** Formats timestamps according to the preferences. */
export interface DateFormatter {
  /** The calendar date, e.g. `Jan 5, 2026` or `2026-01-05`. */
  date(ms: number): string;
  /** Date and time. */
  dateTime(ms: number): string;
  /** `3 hours ago` style text relative to `nowMs`; falls back to `dateTime` beyond 30 days. */
  relative(ms: number, nowMs: number): string;
  /** Date, or relative text when the preference is `relative`. */
  auto(ms: number, nowMs: number): string;
}

const relativeUnits: readonly (readonly [Intl.RelativeTimeFormatUnit, number])[] = [
  ['day', 86_400_000],
  ['hour', 3_600_000],
  ['minute', 60_000],
  ['second', 1000],
];

/**
 * Builds a {@link DateFormatter}. `language` must already be resolved (see
 * {@link resolveLanguage}). `iso` prints `YYYY-MM-DD` and `YYYY-MM-DD HH:mm` in 24-hour time.
 */
export function createDateFormatter(prefs: LocalePreferences, language: string): DateFormatter {
  const timeZone = prefs.timeZone === 'utc' ? 'UTC' : undefined;
  const hour12 = prefs.timeFormat === '12h' ? true : prefs.timeFormat === '24h' ? false : undefined;
  const tz = timeZone === undefined ? {} : { timeZone };
  const h12 = hour12 === undefined ? {} : { hour12 };
  const dateFmt = new Intl.DateTimeFormat(language, {
    year: 'numeric',
    month: 'short',
    day: 'numeric',
    ...tz,
  });
  const timeFmt = new Intl.DateTimeFormat(language, {
    hour: 'numeric',
    minute: '2-digit',
    ...h12,
    ...tz,
  });
  const isoParts = new Intl.DateTimeFormat('en-CA', {
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
    ...tz,
  });
  const rtf = new Intl.RelativeTimeFormat(language, { numeric: 'auto' });

  const iso = (ms: number): { date: string; time: string } => {
    const p: Record<string, string> = {};
    for (const part of isoParts.formatToParts(ms)) p[part.type] = part.value;
    return {
      date: `${p['year'] ?? ''}-${p['month'] ?? ''}-${p['day'] ?? ''}`,
      time: `${p['hour'] ?? ''}:${p['minute'] ?? ''}`,
    };
  };

  const date = (ms: number): string =>
    prefs.dateFormat === 'iso' ? iso(ms).date : dateFmt.format(ms);
  const dateTime = (ms: number): string => {
    if (prefs.dateFormat === 'iso') {
      const i = iso(ms);
      return `${i.date} ${i.time}`;
    }
    return `${dateFmt.format(ms)} ${timeFmt.format(ms)}`;
  };
  const relative = (ms: number, nowMs: number): string => {
    const diff = ms - nowMs;
    const abs = Math.abs(diff);
    if (abs > 30 * 86_400_000) return dateTime(ms);
    for (const [unit, size] of relativeUnits) {
      if (abs >= size || unit === 'second') return rtf.format(Math.trunc(diff / size), unit);
    }
    return dateTime(ms);
  };
  return {
    date,
    dateTime,
    relative,
    auto: (ms, nowMs) => (prefs.dateFormat === 'relative' ? relative(ms, nowMs) : date(ms)),
  };
}
