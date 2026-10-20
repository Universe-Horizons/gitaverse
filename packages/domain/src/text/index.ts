/**
 * text/ (M-07 text-codecs): pure encoding, EOL, MIME-sniffing and word-diff utilities.
 *
 * Notes on deviations from the plan interface:
 * - `DiffLine` is owned by model/ (M-02) which is not yet implemented; `intralineDiff` accepts the structural subset
 *   `IntralineInputLine` ({ kind, text }), which every `DiffLine` satisfies.
 * - `IntralinePair` is defined here: { delIndex, addIndex, segments, similarity }.
 * - `normalizeEol` accepts only 'lf' | 'crlf'. `decodeText` strips one matching leading BOM.
 * - Extra exports: `sniffBinary` lives with the encoding code; type names `TextEncodingName`, `EolStyle`, etc.
 */
export * from './encoding.js';
export * from './eol.js';
export * from './sniff-mime.js';
export * from './word-diff.js';
export * from './intraline.js';
