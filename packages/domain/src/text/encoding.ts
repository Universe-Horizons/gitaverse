/** Encoding detection and lossy-aware decode/encode. Pure; never throws. */

import { startsWithBytes } from './bytes.js';

export type TextEncodingName = 'utf-8' | 'utf-16le' | 'utf-16be' | 'latin1' | 'binary';

export interface EncodingDetection {
  readonly encoding: TextEncodingName;
  readonly bom: boolean;
  /** 0..1; 1 means certain (BOM, empty input or pure ASCII). */
  readonly confidence: number;
}

export interface DecodedText {
  readonly text: string;
  /** True when some input could not be represented and was replaced with U+FFFD. */
  readonly lossy: boolean;
}

type CodecName = 'utf-8' | 'utf-16le' | 'utf-16be' | 'latin1';

/** Bytes inspected by the heuristics (matches git's own binary check window). */
const SAMPLE_SIZE = 8000;
const CHUNK = 8192;
const REPLACEMENT = 0xfffd;

const strictUtf8 = new TextDecoder('utf-8', { fatal: true, ignoreBOM: true });
const lenientUtf8 = new TextDecoder('utf-8', { fatal: false, ignoreBOM: true });
const utf8Encoder = new TextEncoder();

function normalizeName(name: string): CodecName | 'binary' | undefined {
  switch (name.trim().toLowerCase().replace(/_/g, '-')) {
    case 'utf-8':
    case 'utf8':
      return 'utf-8';
    case 'utf-16le':
    case 'utf16le':
    case 'utf-16':
    case 'ucs-2le':
      return 'utf-16le';
    case 'utf-16be':
    case 'utf16be':
    case 'ucs-2be':
      return 'utf-16be';
    case 'latin1':
    case 'latin-1':
    case 'iso-8859-1':
    case 'iso8859-1':
      return 'latin1';
    case 'binary':
      return 'binary';
    default:
      return undefined;
  }
}

function isValidUtf8(bytes: Uint8Array): boolean {
  try {
    strictUtf8.decode(bytes);
    return true;
  } catch {
    return false;
  }
}

/** Scans for a UTF-16 pattern: ASCII-range text has a zero byte in every other position. */
function sniffUtf16WithoutBom(sample: Uint8Array): 'utf-16le' | 'utf-16be' | undefined {
  const pairs = Math.floor(sample.length / 2);
  if (pairs < 2) return undefined;
  let evenZero = 0;
  let oddZero = 0;
  for (let i = 0; i < pairs; i += 1) {
    if (sample[2 * i] === 0) evenZero += 1;
    if (sample[2 * i + 1] === 0) oddZero += 1;
  }
  if (oddZero / pairs >= 0.85 && evenZero / pairs <= 0.1) return 'utf-16le';
  if (evenZero / pairs >= 0.85 && oddZero / pairs <= 0.1) return 'utf-16be';
  return undefined;
}

/** Share of C0 control bytes (excluding tab, LF, CR, FF, ESC, BS) in the sample. */
function suspiciousControlRatio(sample: Uint8Array): number {
  if (sample.length === 0) return 0;
  let n = 0;
  for (const b of sample) {
    if (
      b < 0x20 &&
      b !== 0x09 &&
      b !== 0x0a &&
      b !== 0x0d &&
      b !== 0x0c &&
      b !== 0x1b &&
      b !== 0x08
    )
      n += 1;
    else if (b === 0x7f) n += 1;
  }
  return n / sample.length;
}

function isAscii(bytes: Uint8Array): boolean {
  for (const b of bytes) if (b >= 0x80) return false;
  return true;
}

function acceptsHint(hint: CodecName, bytes: Uint8Array): boolean {
  switch (hint) {
    case 'latin1':
      return true;
    case 'utf-8':
      return isValidUtf8(bytes);
    case 'utf-16le':
    case 'utf-16be':
      return bytes.length % 2 === 0 && !decodeUtf16(bytes, hint === 'utf-16le').lossy;
  }
}

/**
 * Detects the encoding of a byte buffer. A BOM always wins; then NUL/UTF-16 patterns, then the caller's hint
 * (honoured only when the bytes decode losslessly with it), then strict UTF-8 validity, then a latin1 fallback.
 * Buffers that look like binary data report `binary`, except that a UTF-16 hint is consulted before NUL bytes mark
 * the buffer binary, since NULs are inherent to UTF-16.
 */
export function detectEncoding(bytes: Uint8Array, hint?: string): EncodingDetection {
  if (startsWithBytes(bytes, 0xef, 0xbb, 0xbf))
    return { encoding: 'utf-8', bom: true, confidence: 1 };
  if (startsWithBytes(bytes, 0xff, 0xfe)) return { encoding: 'utf-16le', bom: true, confidence: 1 };
  if (startsWithBytes(bytes, 0xfe, 0xff)) return { encoding: 'utf-16be', bom: true, confidence: 1 };
  if (bytes.length === 0) return { encoding: 'utf-8', bom: false, confidence: 1 };

  const hinted = hint === undefined ? undefined : normalizeName(hint);
  const sample = bytes.subarray(0, SAMPLE_SIZE);
  if (sample.includes(0)) {
    const utf16 = sniffUtf16WithoutBom(sample);
    if (utf16 !== undefined) return { encoding: utf16, bom: false, confidence: 0.8 };
    // Text that is mostly outside Latin script has too few zero bytes for the pattern above; the hint decides.
    if ((hinted === 'utf-16le' || hinted === 'utf-16be') && acceptsHint(hinted, bytes))
      return { encoding: hinted, bom: false, confidence: 0.9 };
    return { encoding: 'binary', bom: false, confidence: 0.95 };
  }
  if (suspiciousControlRatio(sample) > 0.3)
    return { encoding: 'binary', bom: false, confidence: 0.7 };

  if (hinted !== undefined && hinted !== 'binary' && acceptsHint(hinted, bytes)) {
    return { encoding: hinted, bom: false, confidence: 0.9 };
  }
  if (isAscii(bytes)) return { encoding: 'utf-8', bom: false, confidence: 1 };
  if (isValidUtf8(bytes)) return { encoding: 'utf-8', bom: false, confidence: 0.98 };
  return { encoding: 'latin1', bom: false, confidence: 0.5 };
}

function fromCodeUnits(units: Uint16Array | Uint8Array, length: number): string {
  const parts: string[] = [];
  for (let i = 0; i < length; i += CHUNK) {
    parts.push(String.fromCharCode(...units.subarray(i, Math.min(length, i + CHUNK))));
  }
  return parts.join('');
}

function decodeUtf16(bytes: Uint8Array, littleEndian: boolean): DecodedText {
  let start = 0;
  if (littleEndian && startsWithBytes(bytes, 0xff, 0xfe)) start = 2;
  if (!littleEndian && startsWithBytes(bytes, 0xfe, 0xff)) start = 2;
  const unitCount = (bytes.length - start) >> 1;
  const units = new Uint16Array(unitCount);
  const view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  let lossy = (bytes.length - start) % 2 === 1;
  for (let i = 0; i < unitCount; i += 1) units[i] = view.getUint16(start + 2 * i, littleEndian);
  // Replace unpaired surrogates so the result is a well-formed string.
  for (let i = 0; i < unitCount; i += 1) {
    const u = units[i] ?? 0;
    if (u >= 0xd800 && u <= 0xdbff) {
      const next = i + 1 < unitCount ? (units[i + 1] ?? 0) : 0;
      if (next >= 0xdc00 && next <= 0xdfff) i += 1;
      else {
        units[i] = REPLACEMENT;
        lossy = true;
      }
    } else if (u >= 0xdc00 && u <= 0xdfff) {
      units[i] = REPLACEMENT;
      lossy = true;
    }
  }
  let text = fromCodeUnits(units, unitCount);
  if (bytes.length - start === 2 * unitCount + 1) text += String.fromCharCode(REPLACEMENT);
  return { text, lossy };
}

/**
 * Decodes bytes in the named encoding, stripping one leading BOM that matches the encoding. Invalid sequences become
 * U+FFFD and set `lossy`. `latin1` and `binary` map each byte to the code point of the same value (never lossy).
 * An unknown encoding name is decoded as UTF-8 and reported lossy.
 */
export function decodeText(bytes: Uint8Array, encoding: string): DecodedText {
  const codec = normalizeName(encoding);
  switch (codec) {
    case 'utf-16le':
      return decodeUtf16(bytes, true);
    case 'utf-16be':
      return decodeUtf16(bytes, false);
    case 'latin1':
    case 'binary':
      return { text: fromCodeUnits(bytes, bytes.length), lossy: false };
    case 'utf-8':
    case undefined: {
      const body =
        startsWithBytes(bytes, 0xef, 0xbb, 0xbf) && codec === 'utf-8' ? bytes.subarray(3) : bytes;
      const unknown = codec === undefined;
      try {
        return { text: strictUtf8.decode(body), lossy: unknown };
      } catch {
        return { text: lenientUtf8.decode(body), lossy: true };
      }
    }
  }
}

/**
 * Encodes text. UTF-8/UTF-16 optionally get a BOM; unpaired surrogates become U+FFFD; latin1 maps code points above
 * U+00FF to `?`. An unknown encoding name is encoded as UTF-8.
 */
export function encodeText(text: string, encoding: string, bom: boolean): Uint8Array {
  const codec = normalizeName(encoding);
  if (codec === 'latin1' || codec === 'binary') {
    const out = new Uint8Array(text.length);
    let n = 0;
    for (const ch of text) {
      const cp = ch.codePointAt(0) ?? 0x3f;
      if (cp <= 0xff) {
        out[n] = cp;
        n += 1;
      } else {
        // Astral characters occupy two UTF-16 units but become one `?`.
        out[n] = 0x3f;
        n += 1;
      }
    }
    return out.slice(0, n);
  }
  if (codec === 'utf-16le' || codec === 'utf-16be') {
    const little = codec === 'utf-16le';
    const prefix = bom ? 2 : 0;
    const out = new Uint8Array(prefix + text.length * 2);
    const view = new DataView(out.buffer);
    if (bom) view.setUint16(0, 0xfeff, little);
    for (let i = 0; i < text.length; i += 1) {
      let u = text.charCodeAt(i);
      if (u >= 0xd800 && u <= 0xdbff) {
        const next = i + 1 < text.length ? text.charCodeAt(i + 1) : 0;
        if (next >= 0xdc00 && next <= 0xdfff) {
          view.setUint16(prefix + 2 * i, u, little);
          i += 1;
          u = next;
        } else u = REPLACEMENT;
      } else if (u >= 0xdc00 && u <= 0xdfff) u = REPLACEMENT;
      view.setUint16(prefix + 2 * i, u, little);
    }
    return out;
  }
  const body = utf8Encoder.encode(text);
  if (!bom) return body;
  const out = new Uint8Array(body.length + 3);
  out.set([0xef, 0xbb, 0xbf], 0);
  out.set(body, 3);
  return out;
}

/** True when the bytes contain a NUL in git's inspection window (and are not BOM-marked UTF-16). */
export function sniffBinary(bytes: Uint8Array): boolean {
  if (startsWithBytes(bytes, 0xff, 0xfe) || startsWithBytes(bytes, 0xfe, 0xff)) return false;
  return bytes.subarray(0, SAMPLE_SIZE).includes(0);
}
