import type { Signature } from '@git-averse/domain';

const isoOffset = /(?:([+-])(\d{2}):?(\d{2})|Z)$/;
const rawDate = /^(\d{1,15}) ([+-])(\d{2})(\d{2})$/;
const digits = /^\d{1,15}$/;

/** Parses non-negative Unix seconds; `undefined` unless the text is all digits. */
export function parseUnixSeconds(text: string): number | undefined {
  return digits.test(text) ? Number(text) : undefined;
}

function offset(sign: string, hh: string, mm: string): number {
  const minutes = Number(hh) * 60 + Number(mm);
  return sign === '-' ? -minutes : minutes;
}

/** UTC offset in minutes of a strict ISO 8601 date (`%aI`: `2024-01-02T03:04:05+01:30`). */
export function parseIsoOffset(iso: string): number | undefined {
  const m = isoOffset.exec(iso);
  if (m === null) return undefined;
  const [, sign, hh, mm] = m;
  if (sign === undefined || hh === undefined || mm === undefined) return 0;
  return offset(sign, hh, mm);
}

/** A raw git date (`%(taggerdate:raw)`: `1700000000 +0130`). */
export function parseRawDate(text: string): { time: number; offsetMinutes: number } | undefined {
  const m = rawDate.exec(text);
  if (m === null) return undefined;
  const [, time = '', sign = '+', hh = '', mm = ''] = m;
  return { time: Number(time), offsetMinutes: offset(sign, hh, mm) };
}

/** Builds a signature from separately formatted fields; `undefined` when a date part is invalid. */
export function makeSignature(
  name: string,
  email: string,
  unixSeconds: string,
  iso: string,
): Signature | undefined {
  const time = parseUnixSeconds(unixSeconds);
  const offsetMinutes = parseIsoOffset(iso);
  if (time === undefined || offsetMinutes === undefined) return undefined;
  return { name, email, time, offsetMinutes };
}
