/**
 * Conversion of arbitrary values (error details, log fields) into bounded, redacted JSON.
 */
import { AppError, STDERR_TAIL_MAX, redact } from '@git-averse/kernel';

import type { ErrorDto, JsonValue } from '../schemas/common.js';

const maxDepth = 8;
const maxEntries = 256;

/** Keys whose string values are process output: only their tail is kept. */
const outputKey = /^(?:stderr|stdout|stderrTail|stdoutTail|output)$/i;

/** The last `max` UTF-16 code units of `text`, not starting inside a surrogate pair. */
export function tailOf(text: string, max: number): string {
  if (text.length <= max) return text;
  let start = text.length - max;
  const code = text.charCodeAt(start);
  if (code >= 0xdc00 && code <= 0xdfff) start++;
  return text.slice(start);
}

/** The first `max` UTF-16 code units of `text`, not ending inside a surrogate pair. */
export function headOf(text: string, max: number): string {
  if (text.length <= max) return text;
  let end = max;
  const code = text.charCodeAt(end - 1);
  if (code >= 0xd800 && code <= 0xdbff) end--;
  return text.slice(0, end);
}

function capString(key: string | undefined, text: string): string {
  if (key !== undefined && outputKey.test(key)) return tailOf(text, STDERR_TAIL_MAX);
  return headOf(text, STDERR_TAIL_MAX);
}

function isJsonObject(v: JsonValue | undefined): v is Readonly<Record<string, JsonValue>> {
  return typeof v === 'object' && v !== null && !Array.isArray(v);
}

function errorAsJson(d: ErrorDto): JsonValue {
  const message: Record<string, JsonValue> = { key: d.message.key, fallback: d.message.fallback };
  if (d.message.params !== undefined) message['params'] = { ...d.message.params };
  return { code: d.code, message, retryable: d.retryable, details: d.details };
}

function convert(
  value: unknown,
  key: string | undefined,
  depth: number,
  seen: Set<object>,
): JsonValue | undefined {
  switch (typeof value) {
    case 'string':
      return capString(key, value);
    case 'number':
      return Number.isFinite(value) ? value : String(value);
    case 'boolean':
      return value;
    case 'bigint':
      return value.toString();
    case 'undefined':
    case 'function':
    case 'symbol':
      return undefined;
    case 'object':
      break;
  }
  if (value === null) return null;
  if (seen.has(value)) return '[Circular]';
  if (depth >= maxDepth) return '[Truncated]';
  if (AppError.is(value)) return errorAsJson(errorToJson(value, depth + 1, seen));
  if (ArrayBuffer.isView(value) || value instanceof ArrayBuffer) {
    return `[binary ${String(value.byteLength)} bytes]`;
  }
  seen.add(value);
  try {
    if (Array.isArray(value)) {
      const out: JsonValue[] = [];
      for (const item of value.slice(0, maxEntries)) {
        out.push(convert(item, undefined, depth + 1, seen) ?? null);
      }
      return out;
    }
    if (value instanceof Error) {
      return { name: headOf(value.name, 256), message: capString(undefined, value.message) };
    }
    if (value instanceof Map) {
      const out: Record<string, JsonValue> = {};
      let n = 0;
      for (const [k, v] of value) {
        if (n++ >= maxEntries) break;
        const converted = convert(v, String(k), depth + 1, seen);
        if (converted !== undefined) out[String(k)] = converted;
      }
      return out;
    }
    if (value instanceof Set) {
      const out: JsonValue[] = [];
      for (const v of value) {
        if (out.length >= maxEntries) break;
        out.push(convert(v, undefined, depth + 1, seen) ?? null);
      }
      return out;
    }
    const proto: unknown = Object.getPrototypeOf(value);
    if (proto !== Object.prototype && proto !== null) return `[${value.constructor.name}]`;
    const out: Record<string, JsonValue> = {};
    let n = 0;
    for (const [k, v] of Object.entries(value)) {
      if (n++ >= maxEntries) break;
      const converted = convert(v, k, depth + 1, seen);
      if (converted !== undefined) out[k] = converted;
    }
    return out;
  } finally {
    seen.delete(value);
  }
}

function errorToJson(e: AppError, depth: number, seen: Set<object>): ErrorDto {
  const params: Record<string, string | number> = {};
  for (const [k, v] of Object.entries(e.message.params ?? {})) {
    params[k] = typeof v === 'string' ? capString(undefined, v) : v;
  }
  const details = convert(e.details, undefined, depth, seen);
  return {
    code: e.code,
    message: {
      key: e.message.key,
      fallback: capString(undefined, e.message.fallback),
      ...(e.message.params === undefined ? {} : { params }),
    },
    retryable: e.retryable,
    details: isJsonObject(details) ? { ...details } : {},
  };
}

/**
 * `value` as redacted, bounded JSON: credentials removed (`redact`), strings capped at 4 KB
 * (process output keeps its tail), depth and entry counts capped, nested `AppError`s turned
 * into error DTOs (without `cause`), binary data summarised, non-data objects named only.
 * `undefined`, functions and symbols are dropped (`null` inside arrays).
 */
export function toJsonSafe(value: unknown): JsonValue {
  return convert(redact(value), undefined, 0, new Set()) ?? null;
}

/** {@link toJsonSafe} for an object; anything else becomes `{}`. */
export function toJsonObject(value: unknown): Record<string, JsonValue> {
  const json = toJsonSafe(value);
  return isJsonObject(json) ? { ...json } : {};
}

/** The redacted wire form of an `AppError` (no `cause`, details bounded, re-redacted). */
export function errorDtoOf(e: AppError): ErrorDto {
  // `redact` copies the plain parts and masks secrets registered after the error was created.
  const redacted = redact({ message: e.message, details: e.details });
  // redact() of a plain object returns a plain object with the same keys.
  const copy = redacted as { message: AppError['message']; details: AppError['details'] };
  return errorToJson({ ...e, message: copy.message, details: copy.details }, 0, new Set());
}
