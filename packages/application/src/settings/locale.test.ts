import { describe, expect, it } from 'vitest';

import { FakeEnv } from '@git-averse/testing';

import {
  FALLBACK_LANGUAGE,
  createDateFormatter,
  resolveLanguage,
  type LocalePreferences,
} from './locale.js';

const prefs = (over: Partial<LocalePreferences> = {}): LocalePreferences => ({
  language: 'en-US',
  dateFormat: 'locale',
  timeFormat: 'locale',
  timeZone: 'utc',
  ...over,
});

// 2026-03-05T14:07:00Z
const t0 = Date.UTC(2026, 2, 5, 14, 7, 0);

describe('resolveLanguage', () => {
  it('canonicalises explicit tags', () => {
    const env = new FakeEnv();
    expect(resolveLanguage('en-us', env)).toBe('en-US');
    expect(resolveLanguage('DE-de', env)).toBe('de-DE');
  });

  it('falls back for invalid explicit tags', () => {
    expect(resolveLanguage('not a tag', new FakeEnv())).toBe(FALLBACK_LANGUAGE);
  });

  it('reads the system language from LC_ALL, LC_MESSAGES, then LANG', () => {
    expect(resolveLanguage('system', new FakeEnv({ vars: { LANG: 'de_DE.UTF-8' } }))).toBe('de-DE');
    expect(
      resolveLanguage(
        'system',
        new FakeEnv({ vars: { LANG: 'de_DE.UTF-8', LC_MESSAGES: 'fr_FR.UTF-8' } }),
      ),
    ).toBe('fr-FR');
    expect(
      resolveLanguage(
        'system',
        new FakeEnv({ vars: { LANG: 'de_DE', LC_MESSAGES: 'fr_FR', LC_ALL: 'es_ES.UTF-8' } }),
      ),
    ).toBe('es-ES');
  });

  it('handles modifiers, C and POSIX, and missing variables', () => {
    expect(resolveLanguage('system', new FakeEnv({ vars: { LANG: 'sr_RS@latin' } }))).toBe('sr-RS');
    expect(
      resolveLanguage('system', new FakeEnv({ vars: { LC_ALL: 'C', LANG: 'pt_BR.UTF-8' } })),
    ).toBe('pt-BR');
    expect(resolveLanguage('system', new FakeEnv({ vars: { LANG: 'POSIX' } }))).toBe(
      FALLBACK_LANGUAGE,
    );
    expect(resolveLanguage('system', new FakeEnv())).toBe(FALLBACK_LANGUAGE);
    expect(resolveLanguage('system', new FakeEnv({ vars: { LANG: '' } }))).toBe(FALLBACK_LANGUAGE);
    expect(resolveLanguage('system', new FakeEnv({ vars: { LANG: '???' } }))).toBe(
      FALLBACK_LANGUAGE,
    );
  });

  it('works on win32 environments with case-insensitive names', () => {
    expect(
      resolveLanguage('system', new FakeEnv({ platform: 'win32', vars: { lang: 'it_IT' } })),
    ).toBe('it-IT');
  });
});

describe('createDateFormatter', () => {
  it('formats the locale date and time in UTC', () => {
    const f = createDateFormatter(prefs(), 'en-US');
    expect(f.date(t0)).toBe('Mar 5, 2026');
    expect(f.dateTime(t0)).toMatch(/^Mar 5, 2026 2:07\sPM$/);
  });

  it('respects 12h and 24h preferences', () => {
    expect(createDateFormatter(prefs({ timeFormat: '24h' }), 'en-US').dateTime(t0)).toBe(
      'Mar 5, 2026 14:07',
    );
    expect(createDateFormatter(prefs({ timeFormat: '12h' }), 'de-DE').dateTime(t0)).toMatch(
      /2:07\sPM$/i,
    );
  });

  it('formats ISO regardless of language', () => {
    for (const language of ['en-US', 'de-DE', 'ja-JP', 'ar-EG']) {
      const f = createDateFormatter(prefs({ dateFormat: 'iso', language }), language);
      expect(f.date(t0)).toBe('2026-03-05');
      expect(f.dateTime(t0)).toBe('2026-03-05 14:07');
    }
  });

  it('ISO uses 24 hour time at midnight', () => {
    const f = createDateFormatter(prefs({ dateFormat: 'iso' }), 'en-US');
    expect(f.dateTime(Date.UTC(2026, 0, 1, 0, 5))).toBe('2026-01-01 00:05');
  });

  it('localises to the language', () => {
    expect(createDateFormatter(prefs({ language: 'de-DE' }), 'de-DE').date(t0)).toMatch(
      /5\. M(ä|a)rz 2026|05\.03\.2026|5\. Mär 2026/,
    );
  });

  it('time zone utc vs local differ in representation but both work', () => {
    const local = createDateFormatter(prefs({ timeZone: 'local' }), 'en-US');
    expect(local.date(t0)).toMatch(/2026/);
  });

  it('relative text up to 30 days then falls back to the date', () => {
    const f = createDateFormatter(prefs({ dateFormat: 'relative' }), 'en-US');
    expect(f.relative(t0 - 3 * 3_600_000, t0)).toBe('3 hours ago');
    expect(f.relative(t0 + 2 * 86_400_000, t0)).toBe('in 2 days');
    expect(f.relative(t0 - 5 * 60_000, t0)).toBe('5 minutes ago');
    expect(f.relative(t0 - 10_000, t0)).toBe('10 seconds ago');
    expect(f.relative(t0, t0)).toBe('now');
    expect(f.relative(t0 - 40 * 86_400_000, t0)).toMatch(/^Jan 24, 2026/);
  });

  it('auto uses relative only for the relative preference', () => {
    const rel = createDateFormatter(prefs({ dateFormat: 'relative' }), 'en-US');
    expect(rel.auto(t0 - 3_600_000, t0)).toBe('1 hour ago');
    const abs = createDateFormatter(prefs(), 'en-US');
    expect(abs.auto(t0 - 3_600_000, t0)).toBe('Mar 5, 2026');
  });

  it('handles the epoch and far future timestamps', () => {
    const f = createDateFormatter(prefs({ dateFormat: 'iso' }), 'en-US');
    expect(f.date(0)).toBe('1970-01-01');
    expect(f.date(Date.UTC(9999, 11, 31))).toBe('9999-12-31');
  });
});
