/**
 * JSON codec of envelopes, for text transports (stdio JSON-RPC later, logs, `--json` output).
 *
 * MessagePort keeps typed arrays through structured clone; JSON cannot, so binary data is
 * written as base64: `{"$bin": "<TypedArrayName>", "b64": "..."}`. Numbers JSON cannot hold
 * (`NaN`, `±Infinity`, `-0`) become `{"$num": "NaN" | "Infinity" | "-Infinity" | "-0"}` and
 * bigints `{"$big": "<digits>"}`. Object
 * keys starting with `$` are escaped by doubling the `$`, so no user data can be mistaken for a
 * marker. Typed arrays are encoded in the platform's byte order (little-endian on every
 * supported platform).
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import { isEnvelope, type Envelope } from './envelope.js';

const typedArrays = {
  Int8Array,
  Uint8Array,
  Uint8ClampedArray,
  Int16Array,
  Uint16Array,
  Int32Array,
  Uint32Array,
  Float32Array,
  Float64Array,
  BigInt64Array,
  BigUint64Array,
} as const;

type TypedArrayName = keyof typeof typedArrays;

// The keys of a literal object are exactly its declared names.
const typedArrayNames = Object.keys(typedArrays) as TypedArrayName[];

const alphabet = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
const decodeTable = new Int16Array(128).fill(-1);
for (let i = 0; i < alphabet.length; i++) decodeTable[alphabet.charCodeAt(i)] = i;

/** RFC 4648 base64 (with padding) of `bytes`. */
export function toBase64(bytes: Uint8Array): string {
  let out = '';
  const n = bytes.length;
  let i = 0;
  for (; i + 2 < n; i += 3) {
    const v = ((bytes[i] ?? 0) << 16) | ((bytes[i + 1] ?? 0) << 8) | (bytes[i + 2] ?? 0);
    out +=
      alphabet.charAt(v >>> 18) +
      alphabet.charAt((v >>> 12) & 63) +
      alphabet.charAt((v >>> 6) & 63) +
      alphabet.charAt(v & 63);
  }
  if (i < n) {
    const b0 = bytes[i] ?? 0;
    const b1 = i + 1 < n ? (bytes[i + 1] ?? 0) : 0;
    const v = (b0 << 16) | (b1 << 8);
    out += alphabet.charAt(v >>> 18) + alphabet.charAt((v >>> 12) & 63);
    out += i + 1 < n ? `${alphabet.charAt((v >>> 6) & 63)}=` : '==';
  }
  return out;
}

/** Decodes RFC 4648 base64; `undefined` for malformed input. */
export function fromBase64(text: string): Uint8Array | undefined {
  if (text.length % 4 !== 0) return undefined;
  let pad = 0;
  if (text.endsWith('==')) pad = 2;
  else if (text.endsWith('=')) pad = 1;
  const out = new Uint8Array((text.length / 4) * 3 - pad);
  let o = 0;
  for (let i = 0; i < text.length; i += 4) {
    let v = 0;
    for (let k = 0; k < 4; k++) {
      const c = text.charCodeAt(i + k);
      const isPad = c === 61 && i + k >= text.length - pad;
      const d = isPad ? 0 : c < 128 ? (decodeTable[c] ?? -1) : -1;
      if (d < 0) return undefined;
      v = (v << 6) | d;
    }
    if (o < out.length) out[o++] = (v >>> 16) & 255;
    if (o < out.length) out[o++] = (v >>> 8) & 255;
    if (o < out.length) out[o++] = v & 255;
  }
  return out;
}

function typedArrayName(value: ArrayBufferView): TypedArrayName | undefined {
  for (const name of typedArrayNames) if (value instanceof typedArrays[name]) return name;
  return undefined;
}

function escapeKey(key: string): string {
  return key.startsWith('$') ? `$${key}` : key;
}

function unescapeKey(key: string): string {
  return key.startsWith('$$') ? key.slice(1) : key;
}

function encodeValue(value: unknown): unknown {
  if (typeof value === 'number') {
    if (Number.isNaN(value)) return { $num: 'NaN' };
    if (value === Number.POSITIVE_INFINITY) return { $num: 'Infinity' };
    if (value === Number.NEGATIVE_INFINITY) return { $num: '-Infinity' };
    if (Object.is(value, -0)) return { $num: '-0' };
    return value;
  }
  if (typeof value === 'bigint') return { $big: value.toString() };
  if (typeof value !== 'object' || value === null) return value;
  if (ArrayBuffer.isView(value)) {
    const name = value instanceof DataView ? undefined : typedArrayName(value);
    const bytes = new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
    return { $bin: name ?? 'Uint8Array', b64: toBase64(bytes) };
  }
  if (Array.isArray(value)) return value.map((v: unknown) => encodeValue(v));
  const out: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(value)) {
    if (v !== undefined) out[escapeKey(k)] = encodeValue(v);
  }
  return out;
}

const specialNumbers: Readonly<Record<string, number>> = {
  NaN: Number.NaN,
  Infinity: Number.POSITIVE_INFINITY,
  '-Infinity': Number.NEGATIVE_INFINITY,
  '-0': -0,
};

function isTypedArrayName(name: unknown): name is TypedArrayName {
  return typeof name === 'string' && Object.hasOwn(typedArrays, name);
}

function decodeValue(value: unknown): unknown {
  if (typeof value !== 'object' || value === null) return value;
  if (Array.isArray(value)) return value.map((v: unknown) => decodeValue(v));
  const entries = Object.entries(value);
  if (entries.length === 2 && '$bin' in value && 'b64' in value) {
    const name: unknown = value.$bin;
    const b64: unknown = value.b64;
    if (!isTypedArrayName(name) || typeof b64 !== 'string') {
      throw new SyntaxError('malformed binary value');
    }
    const bytes = fromBase64(b64);
    const Ctor = typedArrays[name];
    if (bytes === undefined || bytes.byteLength % Ctor.BYTES_PER_ELEMENT !== 0) {
      throw new SyntaxError('malformed base64');
    }
    const buffer = new ArrayBuffer(bytes.byteLength);
    new Uint8Array(buffer).set(bytes);
    return new Ctor(buffer);
  }
  if (entries.length === 1 && '$big' in value) {
    const digits: unknown = value.$big;
    if (typeof digits !== 'string' || !/^-?\d+$/.test(digits)) {
      throw new SyntaxError('malformed bigint');
    }
    return BigInt(digits);
  }
  if (entries.length === 1 && '$num' in value) {
    const special: unknown = value.$num;
    if (typeof special !== 'string' || !Object.hasOwn(specialNumbers, special)) {
      throw new SyntaxError('malformed number');
    }
    return specialNumbers[special];
  }
  const out: Record<string, unknown> = {};
  for (const [k, v] of entries) {
    if (k.startsWith('$') && !k.startsWith('$$')) throw new SyntaxError(`unknown marker ${k}`);
    // Own data property: `__proto__` from JSON.parse must stay a plain key.
    Object.defineProperty(out, unescapeKey(k), {
      value: decodeValue(v),
      enumerable: true,
      writable: true,
      configurable: true,
    });
  }
  return out;
}

/** JSON text of `envelope` (typed arrays as base64). */
export function envelopeToJson(envelope: Envelope): string {
  return JSON.stringify(encodeValue(envelope));
}

/**
 * Parses JSON text produced by {@link envelopeToJson}.
 *
 * @returns Err with `ParseError` for text that is not JSON, contains malformed markers or is not
 *   an envelope.
 */
export function envelopeFromJson(text: string): Result<Envelope> {
  let decoded: unknown;
  try {
    decoded = decodeValue(JSON.parse(text));
  } catch (e: unknown) {
    // JSON.parse and the marker decoder throw SyntaxError for malformed input only.
    return err(parseError(e instanceof Error ? e.message : 'malformed JSON'));
  }
  if (!isEnvelope(decoded)) return err(parseError('not an envelope'));
  return ok(decoded);
}

function parseError(reason: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.api.json',
      fallback: 'Malformed API frame: {reason}.',
      params: { reason },
    },
  });
}

/** The JSON codec (additive to the plan's sketch). */
export const wireJson = { encode: envelopeToJson, decode: envelopeFromJson } as const;
