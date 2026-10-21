/**
 * text/ (M-07 text-codecs): pure encoding, EOL, MIME-sniffing and word-diff utilities.
 *
 * Notes on deviations from the plan interface:
 * - `IntralinePair` is defined here: { delIndex, addIndex, segments, similarity }; `DiffLine` comes from model/.
 * - `normalizeEol` accepts only 'lf' | 'crlf'. `decodeText` strips one matching leading BOM.
 * - Extra exports: `sniffBinary` lives with the encoding code; type names `TextEncodingName`, `EolStyle`, etc.
 */
export * from './encoding.js';
export * from './eol.js';
export * from './sniff-mime.js';
export * from './word-diff.js';
export * from './intraline.js';
