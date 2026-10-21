/**
 * Parsing and editing of OpenSSH allowed signers files (`ssh-keygen(1)`, ALLOWED SIGNERS):
 * `principals [options] keytype base64-key [comment]`, `#` comments, blank lines.
 *
 * Edits are textual: every line that is not the target of an edit (comments, blank lines,
 * lines this parser does not understand, option spelling, line endings) is kept byte for byte.
 */
import { ok, type Result } from '@git-averse/kernel';

import { fail } from './errors.js';
import type { AllowedSigner } from './types.js';

const keyTypePattern =
  /^(?:ssh-(?:ed25519|rsa|dss)|ecdsa-sha2-nistp(?:256|384|521)|sk-ssh-ed25519|sk-ecdsa-sha2-nistp256)(?:-cert-v01)?(?:@openssh\.com)?$/;
const base64Pattern = /^[A-Za-z0-9+/]+={0,2}$/;

interface Token {
  readonly text: string;
  readonly start: number;
  readonly end: number;
}

/** Splits on whitespace outside double quotes. */
function tokenize(line: string): Token[] {
  const tokens: Token[] = [];
  let start = -1;
  let quoted = false;
  for (let i = 0; i <= line.length; i++) {
    const c = i < line.length ? line.charAt(i) : ' ';
    const space = !quoted && (c === ' ' || c === '\t');
    if (start < 0) {
      if (!space) start = i;
    } else if (space) {
      tokens.push({ text: line.slice(start, i), start, end: i });
      start = -1;
    }
    if (c === '"') quoted = !quoted;
  }
  return tokens;
}

function unquote(s: string): string {
  return s.length >= 2 && s.startsWith('"') && s.endsWith('"') ? s.slice(1, -1) : s;
}

interface ParsedLine {
  readonly signer: Omit<AllowedSigner, 'line'>;
  /** The line after the first token (principals), starting at the separating whitespace. */
  readonly rest: string;
  readonly firstTokenEnd: number;
}

function parseLine(raw: string): ParsedLine | undefined {
  const trimmed = raw.trimStart();
  if (trimmed === '' || trimmed.startsWith('#')) return undefined;
  const tokens = tokenize(raw);
  const typeIndex = tokens.findIndex((t, i) => i >= 1 && keyTypePattern.test(t.text));
  const first = tokens[0];
  const keyToken = tokens[typeIndex + 1];
  const typeToken = tokens[typeIndex];
  if (first === undefined || typeToken === undefined || keyToken === undefined) return undefined;
  if (!base64Pattern.test(keyToken.text)) return undefined;
  const principals = unquote(first.text)
    .split(',')
    .filter((p) => p !== '');
  if (principals.length === 0) return undefined;
  const options = tokens
    .slice(1, typeIndex)
    .map((t) => t.text)
    .join(' ');
  const comment = raw.slice(keyToken.end).trim();
  return {
    signer: {
      principals,
      ...(options === '' ? {} : { options }),
      keyType: typeToken.text,
      key: keyToken.text,
      ...(comment === '' ? {} : { comment }),
    },
    rest: raw.slice(first.end),
    firstTokenEnd: first.end,
  };
}

/** The entries of an allowed signers file; lines that are not entries are skipped. */
export function parseAllowedSigners(text: string): readonly AllowedSigner[] {
  const out: AllowedSigner[] = [];
  splitLines(text).lines.forEach((raw, i) => {
    const p = parseLine(raw);
    if (p !== undefined) out.push({ ...p.signer, line: i + 1 });
  });
  return out;
}

interface Layout {
  readonly lines: string[];
  readonly eol: '\n' | '\r\n';
  readonly trailingEol: boolean;
}

function splitLines(text: string): Layout {
  if (text === '') return { lines: [], eol: '\n', trailingEol: false };
  const eol = text.includes('\r\n') ? '\r\n' : '\n';
  const lines = text.split(/\r\n|\n/);
  const trailingEol = lines[lines.length - 1] === '';
  if (trailingEol) lines.pop();
  return { lines, eol, trailingEol };
}

function join(l: Layout): string {
  if (l.lines.length === 0) return '';
  return l.lines.join(l.eol) + (l.trailingEol ? l.eol : '');
}

/** A parsed public key line (`type base64 [comment]`). */
export interface PublicKeyLine {
  readonly type: string;
  readonly key: string;
  readonly comment: string;
}

/** Parses one public key (an optional `key::` prefix is accepted). */
export function parsePublicKey(line: string): Result<PublicKeyLine> {
  const text = (line.startsWith('key::') ? line.slice(5) : line).trim();
  if (/[\r\n\0]/.test(text)) {
    return fail('InvalidArgument', 'invalidKey', 'A public key is a single line.');
  }
  const m = /^(\S+)[ \t]+(\S+)(?:[ \t]+(.*))?$/.exec(text);
  const type = m?.[1];
  const key = m?.[2];
  if (type === undefined || key === undefined || !keyTypePattern.test(type)) {
    return fail('InvalidArgument', 'invalidKey', 'Not an SSH public key.');
  }
  if (!base64Pattern.test(key)) {
    return fail('InvalidArgument', 'invalidKey', 'The SSH public key is not valid base64.');
  }
  return ok({ type, key, comment: (m?.[3] ?? '').trim() });
}

/** Principals are patterns without whitespace, commas, quotes or control characters. */
export function validatePrincipal(principal: string): Result<string> {
  // eslint-disable-next-line no-control-regex -- rejecting control characters is the point
  if (principal === '' || principal.length > 256 || /[\s,"\u0000-\u001f\u007f]/.test(principal)) {
    return fail('InvalidArgument', 'invalidPrincipal', 'The signer identity is not usable.');
  }
  return ok(principal);
}

/** Appends an entry unless the principal already has this key. */
export function addSigner(
  text: string,
  principal: string,
  key: PublicKeyLine,
): { readonly text: string; readonly added: boolean } {
  const layout = splitLines(text);
  for (const raw of layout.lines) {
    const p = parseLine(raw);
    if (
      p !== undefined &&
      p.signer.principals.includes(principal) &&
      p.signer.keyType === key.type &&
      p.signer.key === key.key
    ) {
      return { text, added: false };
    }
  }
  const comment = key.comment === '' ? '' : ` ${key.comment}`;
  layout.lines.push(`${principal} namespaces="git" ${key.type} ${key.key}${comment}`);
  return { text: join({ ...layout, trailingEol: true }), added: true };
}

/** Removes `principal` from every entry; an entry left without principals is deleted. */
export function removeSigner(
  text: string,
  principal: string,
): { readonly text: string; readonly removed: number } {
  const layout = splitLines(text);
  let removed = 0;
  const lines: string[] = [];
  for (const raw of layout.lines) {
    const p = parseLine(raw);
    if (!p?.signer.principals.includes(principal)) {
      lines.push(raw);
      continue;
    }
    removed++;
    const left = p.signer.principals.filter((x) => x !== principal);
    if (left.length === 0) continue;
    const joined = left.join(',');
    const lead = raw.slice(0, raw.length - raw.trimStart().length);
    lines.push(`${lead}${/\s/.test(joined) ? `"${joined}"` : joined}${p.rest}`);
  }
  if (removed === 0) return { text, removed };
  return { text: join({ ...layout, lines }), removed };
}
