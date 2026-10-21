/** Decoding for reads and verified encoding for writes (pure; the codecs come from domain). */
import {
  decodeText,
  detectEncoding,
  detectEol,
  encodeText,
  normalizeEol,
  type EolStyle,
  type TextEncodingName,
} from '@git-averse/domain';
import { ok, type Result } from '@git-averse/kernel';

import { filesFail } from './support.js';
import type { WritableEncoding, WriteEol } from './types.js';

/** What a read learns from the bytes of a file. */
export interface DecodedFile {
  readonly binary: boolean;
  readonly content: string;
  readonly encoding: TextEncodingName;
  readonly bom: boolean;
  readonly eol: EolStyle;
  readonly lossy: boolean;
}

/** Decodes the bytes of a file, detecting binary data, encoding, BOM and line endings. */
export function decodeFile(bytes: Uint8Array, hint?: string): DecodedFile {
  const det = detectEncoding(bytes, hint);
  if (det.encoding === 'binary') {
    return { binary: true, content: '', encoding: 'binary', bom: false, eol: 'none', lossy: false };
  }
  const { text, lossy } = decodeText(bytes, det.encoding);
  return {
    binary: false,
    content: text,
    encoding: det.encoding,
    bom: det.bom,
    eol: detectEol(text),
    lossy,
  };
}

/** Unpaired surrogates cannot be written in UTF-8 or UTF-16. */
const loneSurrogate = /[\uD800-\uDBFF](?![\uDC00-\uDFFF])|(?<![\uD800-\uDBFF])[\uDC00-\uDFFF]/;

/** Code points a single byte cannot hold. */
function beyondLatin1(s: string): boolean {
  for (let i = 0; i < s.length; i++) if (s.charCodeAt(i) > 0xff) return true;
  return false;
}

/** How a save turns text into bytes. */
export interface EncodeSpec {
  readonly encoding: WritableEncoding;
  readonly eol: WriteEol;
  readonly bom: boolean;
}

/**
 * Applies the line-ending choice and encodes `content`.
 *
 * @returns Err with `InvalidArgument` (`files.unencodable`) when the text has characters the
 * encoding cannot represent (the codecs would silently substitute them), so a save never
 * corrupts content.
 */
export function encodeContent(content: string, spec: EncodeSpec): Result<Uint8Array> {
  const bad = spec.encoding === 'latin1' ? beyondLatin1(content) : loneSurrogate.test(content);
  if (bad) {
    return filesFail(
      'InvalidArgument',
      'unencodable',
      'The text has characters that cannot be saved in the chosen encoding.',
      { encoding: spec.encoding },
    );
  }
  const text = spec.eol === 'keep' ? content : normalizeEol(content, spec.eol);
  const bom = spec.bom && spec.encoding !== 'latin1';
  return ok(encodeText(text, spec.encoding, bom));
}
