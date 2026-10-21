/**
 * Commit message helpers: co-author trailers (F-053) and commit templates with comment lines
 * stripped (F-048).
 */
import { formatIdentity, parseTrailers, type Identity } from '@git-averse/domain';

/** The trailer token GitHub, GitLab and others read co-authors from. */
export const coAuthorToken = 'Co-authored-by';

const emailOf = (formatted: string): string => {
  const open = formatted.lastIndexOf('<');
  return (open < 0 ? formatted : formatted.slice(open + 1, formatted.length - 1))
    .trim()
    .toLowerCase();
};

/**
 * `message` with a `Co-authored-by: Name <email>` trailer per co-author, appended to the
 * message's trailer block (or as a new block after a blank line). Co-authors already present
 * (same e-mail, case-insensitive) and duplicates are skipped; identities without an e-mail are
 * ignored. Trailing whitespace of the message is trimmed; the result has no final newline.
 */
export function previewTrailers(message: string, coAuthors: readonly Identity[]): string {
  const text = message.replace(/\s+$/, '');
  const nl = text.indexOf('\n');
  const body = nl < 0 ? '' : text.slice(nl + 1);
  const { trailers } = parseTrailers(body);
  const seen = new Set(
    trailers
      .filter((t) => t.token.toLowerCase() === coAuthorToken.toLowerCase())
      .map((t) => emailOf(t.value)),
  );
  const lines: string[] = [];
  for (const who of coAuthors) {
    const formatted = formatIdentity(who);
    const email = emailOf(formatted);
    if (email === '' || seen.has(email)) continue;
    seen.add(email);
    lines.push(`${coAuthorToken}: ${formatted}`);
  }
  if (lines.length === 0) return text;
  const separator = trailers.length > 0 ? '\n' : '\n\n';
  return `${text}${separator}${lines.join('\n')}`;
}

/**
 * The template text without comment lines (lines starting with `commentChar`, as git strips
 * them from the final message) and without trailing blank lines. CRLF line ends become LF.
 */
export function stripTemplateComments(template: string, commentChar = '#'): string {
  const lines = template.replace(/\r\n/g, '\n').split('\n');
  const kept = commentChar === '' ? lines : lines.filter((l) => !l.startsWith(commentChar));
  while (kept.length > 0 && (kept[kept.length - 1] ?? '').trim() === '') kept.pop();
  return kept.join('\n');
}
