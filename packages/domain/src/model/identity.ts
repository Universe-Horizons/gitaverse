import { ok, type Result } from '@git-averse/kernel';

import { invalidArgument } from './errors.js';

/** A person: display name and e-mail address. */
export interface Identity {
  readonly name: string;
  readonly email: string;
}

/** Characters git strips from names and e-mails because they would break the header format. */
const unsafeChars = /[<>\n\r\0]/g;

function clean(s: string): string {
  return s.replace(unsafeChars, '').trim();
}

/**
 * Formats an identity as `Name <email>` like git's author/committer headers (without the
 * timestamp). `<`, `>`, line breaks and NUL are removed and the parts trimmed, so the output
 * always round-trips through {@link parseIdentity}. An empty name yields `<email>`.
 */
export function formatIdentity(i: Identity): string {
  const name = clean(i.name);
  const email = clean(i.email);
  return name === '' ? `<${email}>` : `${name} <${email}>`;
}

/**
 * Parses `Name <email>` (or `<email>` alone, giving an empty name). Angle brackets are required.
 *
 * @returns Err with InvalidArgument when no single trailing `<...>` group is present, when the
 *   name contains `<`/`>`, or on line breaks and NUL.
 */
export function parseIdentity(s: string): Result<Identity> {
  const fail = (): Result<Identity> =>
    invalidArgument('error.identity.invalid', 'An identity must look like "Name <email>".', s);
  const trimmed = s.trim();
  if (!trimmed.endsWith('>') || /[\n\r\0]/.test(trimmed)) return fail();
  const open = trimmed.lastIndexOf('<');
  if (open < 0) return fail();
  const email = trimmed.slice(open + 1, -1);
  const name = trimmed.slice(0, open).trim();
  // `open` is the last '<', so only a '>' can still appear inside the e-mail.
  if (email.includes('>') || name.includes('<') || name.includes('>')) return fail();
  return ok({ name, email: email.trim() });
}
