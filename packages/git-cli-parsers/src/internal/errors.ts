import { AppError, err, type Err } from '@git-averse/kernel';

import { decodeUtf8 } from './utf8.js';

const EXCERPT_MAX = 80;

/** Context attached to a parse error: which parser, what was wrong, where. */
export interface ParseErrorContext {
  /** Record (or line) number, 0-based, when the parser counts them. */
  readonly record?: number;
  /** A short excerpt of the offending bytes (truncated, redacted by AppError.create). */
  readonly near?: Uint8Array | string;
}

/**
 * Builds the `ParseError` every parser returns when git output does not match the expected
 * grammar. Parsers never guess: a mismatch is reported, not repaired.
 */
export function parseError(parser: string, reason: string, ctx: ParseErrorContext = {}): AppError {
  const details: Record<string, unknown> = { parser, reason };
  if (ctx.record !== undefined) details['record'] = ctx.record;
  if (ctx.near !== undefined) {
    const text =
      typeof ctx.near === 'string' ? ctx.near : decodeUtf8(ctx.near.subarray(0, EXCERPT_MAX));
    details['near'] = text.length > EXCERPT_MAX ? `${text.slice(0, EXCERPT_MAX)}...` : text;
  }
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.parse.gitOutput',
      fallback: 'Unexpected output from git ({parser}): {reason}.',
      params: { parser, reason },
    },
    details,
  });
}

/** `err(parseError(...))`. */
export function parseFail(parser: string, reason: string, ctx?: ParseErrorContext): Err<AppError> {
  return err(parseError(parser, reason, ctx));
}
