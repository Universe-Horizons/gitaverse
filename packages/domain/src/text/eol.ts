/** Line-ending detection and normalisation. A CR not followed by LF (classic Mac) is neither counted nor rewritten; extra CRs directly before an LF are collapsed. */

/** `none` means the text has no LF at all; `mixed` means both bare LF and CRLF occur. */
export type EolStyle = 'lf' | 'crlf' | 'mixed' | 'none';

/** Classifies the line endings of `text` by its LFs (a lone CR is not a line ending). Stops at the first mix. */
export function detectEol(text: string): EolStyle {
  let crlf = 0;
  let lf = 0;
  let i = text.indexOf('\n');
  while (i !== -1) {
    if (i > 0 && text.charCodeAt(i - 1) === 13) crlf += 1;
    else lf += 1;
    if (crlf > 0 && lf > 0) return 'mixed';
    i = text.indexOf('\n', i + 1);
  }
  if (crlf > 0) return 'crlf';
  return lf > 0 ? 'lf' : 'none';
}

/** Rewrites every line ending to the requested style. Idempotent. */
export function normalizeEol(text: string, eol: 'lf' | 'crlf'): string {
  return eol === 'lf' ? text.replace(/\r+\n/g, '\n') : text.replace(/\r*\n/g, '\r\n');
}
