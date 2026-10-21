/**
 * Narrowing helpers for the untyped JSON of the Azure DevOps REST API. Every reader is total: a
 * missing or mistyped field yields `undefined` (or the given fallback), never an exception.
 */

/** A JSON object. */
export type JsonObject = Readonly<Record<string, unknown>>;

/** `x` as an object, or `undefined` for arrays, `null` and primitives. */
export function asObject(x: unknown): JsonObject | undefined {
  return typeof x === 'object' && x !== null && !Array.isArray(x)
    ? // Invariant: a non-null, non-array object has string keys; values stay `unknown`.
      (x as JsonObject)
    : undefined;
}

/** `x` as an array (elements stay `unknown`), or `[]`. */
export function asArray(x: unknown): readonly unknown[] {
  return Array.isArray(x) ? (x as readonly unknown[]) : []; // Invariant: Array.isArray checked.
}

/** A string field, or `undefined`. */
export function str(o: JsonObject | undefined, key: string): string | undefined {
  const v = o?.[key];
  return typeof v === 'string' ? v : undefined;
}

/** A finite number field, or `undefined`. */
export function num(o: JsonObject | undefined, key: string): number | undefined {
  const v = o?.[key];
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

/** A boolean field, or `undefined`. */
export function bool(o: JsonObject | undefined, key: string): boolean | undefined {
  const v = o?.[key];
  return typeof v === 'boolean' ? v : undefined;
}

/** A nested object field, or `undefined`. */
export function obj(o: JsonObject | undefined, key: string): JsonObject | undefined {
  return asObject(o?.[key]);
}

/** The object elements of an array field (other elements are dropped). */
export function objects(o: JsonObject | undefined, key: string): readonly JsonObject[] {
  const out: JsonObject[] = [];
  for (const e of asArray(o?.[key])) {
    const x = asObject(e);
    if (x !== undefined) out.push(x);
  }
  return out;
}

/**
 * Unix seconds of an ISO-8601 timestamp (Azure writes `2024-03-05T10:20:30.123Z`, sometimes with
 * 7 fractional digits); 0 for absent or unparsable values and the `0001-01-01` "unset" date.
 */
export function isoSeconds(value: unknown): number {
  if (typeof value !== 'string') return 0;
  const m =
    /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2}):(\d{2})(?:\.(\d+))?(Z|[+-]\d{2}:\d{2})?$/.exec(value);
  if (m === null) return 0;
  const [, y, mo, d, h, mi, s, , zone] = m;
  const year = Number(y);
  if (year < 1970) return 0;
  const days = daysFromCivil(year, Number(mo), Number(d));
  let seconds = days * 86_400 + Number(h) * 3600 + Number(mi) * 60 + Number(s);
  if (zone !== undefined && zone !== 'Z') {
    const sign = zone.startsWith('-') ? -1 : 1;
    const offset = Number(zone.slice(1, 3)) * 3600 + Number(zone.slice(4, 6)) * 60;
    seconds -= sign * offset;
  }
  return Number.isFinite(seconds) && seconds >= 0 ? seconds : 0;
}

/** Days since 1970-01-01 of a proleptic Gregorian date (Hinnant's algorithm). */
function daysFromCivil(y0: number, m: number, d: number): number {
  const y = m <= 2 ? y0 - 1 : y0;
  const era = Math.floor(y / 400);
  const yoe = y - era * 400;
  const doy = Math.floor((153 * (m > 2 ? m - 3 : m + 9) + 2) / 5) + d - 1;
  const doe = yoe * 365 + Math.floor(yoe / 4) - Math.floor(yoe / 100) + doy;
  return era * 146_097 + doe - 719_468;
}

/** Parses JSON text; `undefined` when it is not valid JSON. */
export function parseJson(text: string): unknown {
  try {
    return JSON.parse(text) as unknown; // Invariant: JSON.parse output is plain data, typed unknown.
  } catch (e: unknown) {
    if (e instanceof SyntaxError) return undefined;
    throw e;
  }
}

/** Escapes text for an HTML element body. */
export function escapeHtml(text: string): string {
  return text
    .replace(/&/g, '&amp;')
    .replace(/</g, '&lt;')
    .replace(/>/g, '&gt;')
    .replace(/"/g, '&quot;');
}

const namedEntities: Readonly<Record<string, string>> = {
  amp: '&',
  lt: '<',
  gt: '>',
  quot: '"',
  apos: "'",
  nbsp: ' ',
};

/** Decodes the HTML entities Azure DevOps rich text uses. */
function decodeEntities(text: string): string {
  return text.replace(/&(#x[0-9a-f]+|#\d+|[a-z]+);/gi, (whole, name: string) => {
    const lower = name.toLowerCase();
    if (lower.startsWith('#x') || lower.startsWith('#')) {
      const cp = lower.startsWith('#x')
        ? parseInt(lower.slice(2), 16)
        : parseInt(lower.slice(1), 10);
      return Number.isInteger(cp) && cp > 0 && cp <= 0x10ffff && !(cp >= 0xd800 && cp <= 0xdfff)
        ? String.fromCodePoint(cp)
        : whole;
    }
    return namedEntities[lower] ?? whole;
  });
}

/** Rich-text (HTML) work item fields to plain text: line breaks kept, tags dropped. */
export function htmlToText(html: string): string {
  const withBreaks = html
    .replace(/\r\n?/g, '\n')
    .replace(/<br\s*\/?>/gi, '\n')
    .replace(/<\/(p|div|li|h[1-6]|tr|pre|blockquote)>/gi, '\n')
    .replace(/<li[^>]*>/gi, '- ')
    .replace(/<[^>]*>/g, '');
  return decodeEntities(withBreaks)
    .replace(/\n{3,}/g, '\n\n')
    .replace(/^\n+|\n+$/g, '');
}

/** Plain text to the HTML Azure DevOps stores in rich-text fields. */
export function textToHtml(text: string): string {
  if (text === '') return '';
  return `<div>${escapeHtml(text.replace(/\r\n?/g, '\n')).replace(/\n/g, '<br>')}</div>`;
}
