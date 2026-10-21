import type { RefName } from '@git-averse/domain';
import type { Result } from '@git-averse/kernel';

import { parseFail } from '../internal/errors.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { refNameValue } from '../internal/values.js';

const PARSER = 'check-ref-format';

/**
 * Parses the stdout of `git check-ref-format --normalize <refname>`: the normalised name and a
 * newline. (git exits 1 with no output for an invalid name; that is the executor's concern.)
 */
export class CheckRefFormatParser {
  /** @returns the normalised name, or Err with ParseError for empty or multi-line output. */
  parseAll(bytes: Uint8Array): Result<RefName> {
    let text = decodeUtf8(bytes);
    if (text.endsWith('\n')) text = text.slice(0, -1);
    if (text === '' || text.includes('\n'))
      return parseFail(PARSER, 'expected exactly one line', { near: text });
    return refNameValue(PARSER, text);
  }
}
