/**
 * Incremental UTF-8 decoder for chunked git output.
 *
 * A multi-byte sequence split across chunks is held back until its remaining bytes arrive, so
 * concatenating the results of `decode` over any chunking equals decoding the whole input at
 * once. Invalid sequences become U+FFFD exactly as a one-shot `TextDecoder('utf-8')` with
 * `ignoreBOM: true` would produce them (a leading BOM is kept as U+FEFF).
 */
export class Utf8StreamDecoder {
  #decoder = new TextDecoder('utf-8', { fatal: false, ignoreBOM: true });

  /**
   * Decodes `chunk`. Pass `final: true` with the last chunk (it may be empty) to flush a pending
   * incomplete sequence as U+FFFD; the decoder can then be reused for a new stream.
   */
  decode(chunk: Uint8Array, final = false): string {
    return this.#decoder.decode(chunk, { stream: !final });
  }
}
