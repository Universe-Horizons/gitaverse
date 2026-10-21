/**
 * `BlobService`: file content at a revision, decoded to text when it is text (F-035, F-039).
 */
import {
  decodeText,
  detectEncoding,
  detectEol,
  sniffMime,
  type Blob,
  type EolStyle,
  type RepoRelativePath,
  type Revspec,
  type TextEncodingName,
} from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type TimerSource } from '@git-averse/kernel';

import { invalidArgument, scoped } from './internal/call.js';
import { oidRevspec, resolveRev } from './internal/revs.js';
import type { QuerySession } from './session-view.js';
import type { QueryServiceDeps } from './types.js';

/** Decoded text of a blob. */
export interface BlobText {
  readonly encoding: Exclude<TextEncodingName, 'binary'>;
  readonly eol: EolStyle;
  readonly content: string;
  /** Some bytes could not be decoded (replaced with U+FFFD), e.g. a cut multi-byte sequence. */
  readonly lossy: boolean;
  /** The bytes started with a byte order mark (not part of `content`). */
  readonly bom: boolean;
}

/** A blob plus its text when it is not binary. */
export type BlobView = Blob & { readonly text?: BlobText };

/** Options of {@link BlobService.read}. */
export interface BlobReadRequest {
  /** Read at most this many bytes (positive integer); `truncated` reports a cut. */
  readonly maxBytes: number;
}

/**
 * Reads blobs (Facade over `BlobPort` and the text codecs).
 *
 * `rev` is resolved to a commit id under a snapshot read, so the cache key (commit, path,
 * byte cap) names immutable content; blobs are cached in `SessionCaches.blobs` (byte-bounded,
 * shared session budget). Binary content (NUL bytes, control characters, the engine's binary
 * sniff, unless the bytes are recognisably UTF-16) gets no `text`; `info.mime` is filled from the content and the path when the engine
 * reports none (image diffs, F-039).
 */
export class BlobService {
  readonly #clock: TimerSource | undefined;

  constructor(deps: QueryServiceDeps = {}) {
    this.#clock = deps.clock;
  }

  /**
   * The content of `path` at `rev`.
   *
   * @returns Err with `NotFound` when `path` does not exist at `rev`, `UnknownRevision` for
   *   `rev`, `InvalidArgument` for a `maxBytes` that is not a positive integer; engine errors;
   *   `Cancelled`/`Timeout`.
   */
  read(
    session: QuerySession,
    rev: Revspec,
    path: RepoRelativePath,
    opts: BlobReadRequest,
    o?: CallOptions,
  ): AsyncResult<BlobView> {
    return scoped(o, this.#clock, 'interactive', async (scope) => {
      if (!Number.isSafeInteger(opts.maxBytes) || opts.maxBytes < 1) {
        return invalidArgument('error.blob.maxBytes', 'The byte limit must be a positive integer.');
      }
      const oid = await resolveRev(session, rev, scope.options);
      if (!oid.ok) return oid;
      const key = `blob:${oid.value}:${String(opts.maxBytes)}:${path}`;
      const cached = session.caches.blobs.get(key);
      if (cached !== undefined) return ok(cached);
      const at = oidRevspec(oid.value);
      if (!at.ok) return at;
      const r = await session.engine.blob.read(
        session.info,
        at.value,
        path,
        { maxBytes: opts.maxBytes },
        scope.options,
      );
      if (!r.ok) return r;
      const view = decorate(r.value, path);
      session.caches.blobs.set(key, view);
      return ok(view);
    });
  }
}

/** Adds the MIME sniff and the decoded text to a blob. */
export function decorate(blob: Blob, path: string): BlobView {
  const mime = blob.info.mime ?? sniffMime(blob.bytes, path);
  const info = mime === undefined ? blob.info : { ...blob.info, mime };
  const base: Blob = info === blob.info ? blob : { ...blob, info };
  const detected = detectEncoding(blob.bytes);
  if (detected.encoding === 'binary') return base;
  // Git's NUL sniff calls BOM-less UTF-16 binary; the encoding detector recognises it.
  const utf16 = detected.encoding === 'utf-16le' || detected.encoding === 'utf-16be';
  if (blob.info.isBinary && !utf16) return base;
  const decoded = decodeText(blob.bytes, detected.encoding);
  return {
    ...base,
    text: {
      encoding: detected.encoding,
      eol: detectEol(decoded.text),
      content: decoded.text,
      lossy: decoded.lossy,
      bom: detected.bom,
    },
  };
}
