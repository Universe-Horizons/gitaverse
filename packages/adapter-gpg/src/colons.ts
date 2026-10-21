/**
 * Parser for `gpg --with-colons` listings of secret keys (doc/DETAILS in the GnuPG sources).
 *
 * Record layout used here (1-based fields, `:` separated):
 *
 * - `sec` / `ssb`: 2 validity, 3 length, 4 algorithm id, 5 long key id, 6 created, 7 expires,
 *   12 capabilities, 17 curve name;
 * - `fpr`: 10 fingerprint (belongs to the closest preceding `sec`/`ssb`);
 * - `uid`: 2 validity, 10 user id (`\xHH` escaped).
 *
 * Every other record type (`pub`, `sub`, `grp`, `tru`, `cfg`, `sig`, ...) is ignored.
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';
import type { GpgKey } from '@git-averse/ports';

type Validity = GpgKey['validity'];

interface Builder {
  keyId: string;
  fingerprint: string | undefined;
  userIds: string[];
  revokedUserIds: string[];
  algorithm: string;
  created: number;
  expires: number | undefined;
  canSign: boolean;
  validity: Validity;
}

const decoder = new TextDecoder('utf-8', { fatal: false });
const encoder = new TextEncoder();

function parseError(line: number, what: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.gpg.parse',
      fallback: 'Unexpected gpg output (line {line}): {what}.',
      params: { line, what },
    },
    details: { line },
  });
}

/** Decodes the `\xHH` escapes gpg uses for `:`, `\` and control characters, then reads UTF-8. */
export function unescapeColons(field: string): string {
  if (!field.includes('\\x')) return field;
  const bytes: number[] = [];
  const raw = encoder.encode(field);
  for (let i = 0; i < raw.length; i++) {
    const b = raw[i];
    const hi = raw[i + 2];
    const lo = raw[i + 3];
    if (b === 0x5c && raw[i + 1] === 0x78 && hi !== undefined && lo !== undefined) {
      const value = Number.parseInt(String.fromCharCode(hi, lo), 16);
      if (!Number.isNaN(value) && /^[0-9a-fA-F]{2}$/.test(String.fromCharCode(hi, lo))) {
        bytes.push(value);
        i += 3;
        continue;
      }
    }
    if (b !== undefined) bytes.push(b);
  }
  return decoder.decode(Uint8Array.from(bytes));
}

function validityOf(flag: string | undefined): Validity {
  switch (flag?.[0] ?? '') {
    case 'r':
      return 'revoked';
    case 'e':
      return 'expired';
    case 'i':
    case 'd':
      return 'invalid';
    case 'u':
    case 'f':
    case 'm':
    case 'n':
      return 'valid';
    default:
      return 'unknown';
  }
}

/** Epoch seconds, or the ISO form `YYYYMMDDTHHMMSS` (UTC) older gpg versions print. */
function parseTime(field: string | undefined): number | undefined {
  if (field === undefined || field === '') return undefined;
  if (/^\d+$/.test(field)) return Number(field);
  const m = /^(\d{4})(\d{2})(\d{2})T(\d{2})(\d{2})(\d{2})$/.exec(field);
  if (m === null) return undefined;
  const ms = Date.UTC(
    Number(m[1]),
    Number(m[2]) - 1,
    Number(m[3]),
    Number(m[4]),
    Number(m[5]),
    Number(m[6]),
  );
  return Math.floor(ms / 1000);
}

function algorithmName(
  id: string | undefined,
  length: string | undefined,
  curve: string | undefined,
): string {
  const bits = length !== undefined && /^\d+$/.test(length) && length !== '0' ? length : '';
  const c = curve !== undefined && curve !== '' ? curve.toLowerCase() : undefined;
  switch (id ?? '') {
    case '1':
    case '2':
    case '3':
      return `rsa${bits}`;
    case '16':
    case '20':
      return `elgamal${bits}`;
    case '17':
      return `dsa${bits}`;
    case '18':
    case '19':
    case '22':
      return c ?? (id === '18' ? 'ecdh' : id === '19' ? 'ecdsa' : 'eddsa');
    default:
      return c ?? `algo${id ?? '0'}`;
  }
}

function finish(b: Builder, line: number): Result<GpgKey> {
  if (b.fingerprint === undefined) return err(parseError(line, `key ${b.keyId} has no fpr record`));
  const base: GpgKey = {
    keyId: b.keyId,
    fingerprint: b.fingerprint,
    // A revoked key has only revoked user ids; they are still the best label for it.
    userIds: b.userIds.length > 0 ? b.userIds : b.revokedUserIds,
    algorithm: b.algorithm,
    created: b.created,
    canSign: b.canSign,
    validity: b.validity,
  };
  return ok(b.expires === undefined ? base : { ...base, expires: b.expires });
}

/**
 * Parses the stdout of `gpg --with-colons --fixed-list-mode --fingerprint --list-secret-keys`.
 *
 * - empty input yields an empty list; CRLF line ends are accepted;
 * - `canSign` is true when the primary key or a usable (not revoked, expired or invalid) subkey
 *   has the signing capability;
 * - revoked user ids are dropped unless every user id is revoked; gpg's order is kept;
 * - expired and revoked state is taken from gpg's validity flag, never recomputed from a clock.
 *
 * @returns Err `ParseError` for a malformed `sec` record or a key without fingerprint.
 */
export function parseColons(stdout: string): Result<readonly GpgKey[]> {
  const keys: GpgKey[] = [];
  let current: Builder | undefined;
  let section: 'primary' | 'sub' | 'skip' = 'skip';
  let subUsable = false;
  let startLine = 0;

  const flush = (): Result<void> => {
    if (current === undefined) return ok(undefined);
    const done = finish(current, startLine);
    current = undefined;
    if (!done.ok) return done;
    keys.push(done.value);
    return ok(undefined);
  };

  const lines = stdout.split('\n');
  for (let i = 0; i < lines.length; i++) {
    const text = (lines[i] ?? '').replace(/\r$/, '');
    if (text === '') continue;
    const f = text.split(':');
    const type = f[0] ?? '';
    switch (type) {
      case 'sec': {
        const flushed = flush();
        if (!flushed.ok) return flushed;
        const keyId = f[4] ?? '';
        const created = parseTime(f[5]);
        if (!/^[0-9A-Fa-f]{8,40}$/.test(keyId))
          return err(parseError(i + 1, 'bad key id in sec record'));
        if (created === undefined) return err(parseError(i + 1, 'bad creation time in sec record'));
        const validity = validityOf(f[1]);
        current = {
          keyId: keyId.toUpperCase(),
          fingerprint: undefined,
          userIds: [],
          revokedUserIds: [],
          algorithm: algorithmName(f[3], f[2], f[16]),
          created,
          expires: parseTime(f[6]),
          canSign: (f[11] ?? '').includes('s'),
          validity,
        };
        startLine = i + 1;
        section = 'primary';
        break;
      }
      case 'ssb': {
        if (current === undefined) break;
        section = 'sub';
        subUsable = !['revoked', 'expired', 'invalid'].includes(validityOf(f[1]));
        if (subUsable && (f[11] ?? '').includes('s')) current.canSign = true;
        break;
      }
      case 'fpr': {
        // Only the primary key's fingerprint is kept; the first one wins.
        if (current !== undefined && section === 'primary' && current.fingerprint === undefined) {
          const fpr = f[9] ?? '';
          if (/^[0-9A-Fa-f]{16,64}$/.test(fpr)) current.fingerprint = fpr.toUpperCase();
        }
        break;
      }
      case 'uid': {
        if (current === undefined) break;
        const raw = f[9] ?? '';
        if (raw === '') break;
        (validityOf(f[1]) === 'revoked' ? current.revokedUserIds : current.userIds).push(
          unescapeColons(raw),
        );
        break;
      }
      case 'pub': {
        const flushed = flush();
        if (!flushed.ok) return flushed;
        section = 'skip';
        break;
      }
      default:
        break;
    }
  }
  const last = flush();
  if (!last.ok) return last;
  return ok(keys);
}
