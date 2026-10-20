import { invariant, ok, type Brand, type Result } from '@git-averse/kernel';

import { invalidArgument } from './errors.js';

/** A git object id: 40 (sha1) or 64 (sha256) lowercase hex characters. */
export type Oid = Brand<string, 'Oid'>;

const sha1Length = 40;
const sha256Length = 64;
const hexPattern = /^[0-9a-fA-F]+$/;

/** Hash algorithm of a repository's object database. */
export type ObjectFormat = 'sha1' | 'sha256';

/**
 * Parses an object id. Accepts exactly 40 or 64 hex digits; upper case input is normalised to the
 * canonical lower case so that equal ids compare equal with `===`.
 *
 * @returns Err with InvalidArgument for any other length or any non-hex character.
 */
export function parseOid(s: string): Result<Oid> {
  if ((s.length !== sha1Length && s.length !== sha256Length) || !hexPattern.test(s)) {
    return invalidArgument(
      'error.oid.invalid',
      'Not a valid object id (expected 40 or 64 hexadecimal characters).',
      s,
    );
  }
  // The pattern and length checks above are the Oid invariant.
  return ok(s.toLowerCase() as Oid);
}

/** Test-only counterpart of {@link parseOid}; throws on invalid input. */
export function unsafeOid(s: string): Oid {
  const r = parseOid(s);
  invariant(r.ok, `unsafeOid: invalid oid ${JSON.stringify(s)}`);
  return r.value;
}

/** The hash algorithm implied by the length of `o`. */
export function oidFormat(o: Oid): ObjectFormat {
  return o.length === sha256Length ? 'sha256' : 'sha1';
}

/** The all-zero id of the given format, git's "no object" marker. */
export function nullOid(format: ObjectFormat): Oid {
  // Zeros of the canonical length satisfy the Oid invariant.
  return '0'.repeat(format === 'sha1' ? sha1Length : sha256Length) as Oid;
}

/** True when `o` is the all-zero id of either format. */
export function isNullOid(o: Oid): boolean {
  return /^0+$/.test(o);
}

const hexDigits = '0123456789abcdef';

/** Value of one hex digit; the Oid invariant guarantees `code` is `0-9`, `a-f` or `A-F`. */
function nibble(code: number): number {
  return code <= 0x39 ? code - 0x30 : (code | 0x20) - 0x57;
}

/**
 * Decodes an id to its raw 20 or 32 bytes. Allocation-free apart from the result, since the
 * graph store calls it once per commit.
 */
export function oidToBytes(o: Oid): Uint8Array {
  const out = new Uint8Array(o.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = (nibble(o.charCodeAt(i * 2)) << 4) | nibble(o.charCodeAt(i * 2 + 1));
  }
  return out;
}

/**
 * Encodes raw object-id bytes as an Oid.
 *
 * @returns Err with InvalidArgument unless `bytes` is exactly 20 or 32 bytes long.
 */
export function oidFromBytes(bytes: Uint8Array): Result<Oid> {
  if (bytes.length !== sha1Length / 2 && bytes.length !== sha256Length / 2) {
    return invalidArgument(
      'error.oid.badByteLength',
      'An object id must be 20 or 32 bytes, got {length}.',
      '',
      { length: bytes.length },
    );
  }
  let hex = '';
  for (const b of bytes) hex += hexDigits.charAt(b >> 4) + hexDigits.charAt(b & 0xf);
  // Hex produced by us has the canonical length and alphabet.
  return ok(hex as Oid);
}
