/** Defensive accessors for decoded Bitbucket JSON (unknown shape, never trusted). */

/** A decoded JSON object. */
export type Obj = Readonly<Record<string, unknown>>;

/** Whether `x` is a non-null, non-array object. */
export function isObj(x: unknown): x is Obj {
  return typeof x === 'object' && x !== null && !Array.isArray(x);
}

/** The string at `o[k]`, or `undefined`. */
export function str(o: Obj | undefined, k: string): string | undefined {
  const v = o?.[k];
  return typeof v === 'string' ? v : undefined;
}

/** The finite number at `o[k]`, or `undefined`. */
export function num(o: Obj | undefined, k: string): number | undefined {
  const v = o?.[k];
  return typeof v === 'number' && Number.isFinite(v) ? v : undefined;
}

/** The boolean at `o[k]`, or `undefined`. */
export function bool(o: Obj | undefined, k: string): boolean | undefined {
  const v = o?.[k];
  return typeof v === 'boolean' ? v : undefined;
}

/** The object at `o[k]`, or `undefined`. */
export function obj(o: Obj | undefined, k: string): Obj | undefined {
  const v = o?.[k];
  return isObj(v) ? v : undefined;
}

/** The objects of the array at `o[k]` (non-objects skipped); empty when absent. */
export function objs(o: Obj | undefined, k: string): readonly Obj[] {
  const v = o?.[k];
  return Array.isArray(v) // Array.isArray narrowed to any[]; elements are checked by isObj.
    ? (v as readonly unknown[]).filter(isObj)
    : [];
}

/** Unix seconds of an ISO-8601 timestamp; `0` when absent or malformed. */
export function seconds(iso: string | undefined): number {
  if (iso === undefined) return 0;
  const ms = Date.parse(iso);
  return Number.isFinite(ms) ? Math.floor(ms / 1000) : 0;
}

/** Decodes UTF-8 JSON; `undefined` when the bytes are not valid JSON. */
export function parseJson(bytes: Uint8Array): unknown {
  if (bytes.length === 0) return undefined;
  try {
    // JSON.parse yields `any`; callers treat it as unknown.
    return JSON.parse(new TextDecoder().decode(bytes)) as unknown;
  } catch {
    return undefined;
  }
}
