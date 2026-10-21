/**
 * Path quoting for patch headers, after git's `quote_c_style` (quote.c).
 *
 * A name is quoted when it contains `"`, `\` or an ASCII control character. Non-ASCII
 * characters are written as raw UTF-8 even inside quotes: `git apply` accepts them, and the
 * output does not depend on `core.quotePath`.
 */

const namedEscapes: Readonly<Record<string, string>> = {
  '\x07': '\\a',
  '\b': '\\b',
  '\t': '\\t',
  '\n': '\\n',
  '\v': '\\v',
  '\f': '\\f',
  '\r': '\\r',
  '"': '\\"',
  '\\': '\\\\',
};

function mustEscape(code: number): boolean {
  return code < 0x20 || code === 0x7f || code === 0x22 || code === 0x5c;
}

/** True when git would C-quote `name` in a patch header. */
export function needsQuoting(name: string): boolean {
  for (let i = 0; i < name.length; i += 1) {
    if (mustEscape(name.charCodeAt(i))) return true;
  }
  return false;
}

/** `name` as it appears in a patch header: unchanged, or C-quoted when needed. */
export function quoteName(name: string): string {
  if (!needsQuoting(name)) return name;
  const out: string[] = ['"'];
  for (const ch of name) {
    const code = ch.charCodeAt(0);
    if (!mustEscape(code)) {
      out.push(ch);
      continue;
    }
    out.push(namedEscapes[ch] ?? `\\${code.toString(8).padStart(3, '0')}`);
  }
  out.push('"');
  return out.join('');
}

/**
 * A `---`/`+++` name: quoted when needed, followed by a TAB when the unquoted name contains a
 * space, as git writes it (diff.c) so that tools reading traditional patches find its end.
 */
export function lineName(prefixed: string): string {
  return quoteName(prefixed) + (prefixed.includes(' ') ? '\t' : '');
}
