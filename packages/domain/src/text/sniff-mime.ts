/** Image MIME sniffing by magic number (path is only consulted for SVG, which has no magic). */

import { startsWithBytes } from './bytes.js';

const BMP_DIB_SIZES = new Set([12, 40, 52, 56, 64, 108, 124]);
/** Bytes of the head inspected for SVG markup. */
const SVG_WINDOW = 4096;
// The default (`ignoreBOM: false`) strips a leading BOM; non-streaming `decode` resets state per call.
const lenientUtf8 = new TextDecoder('utf-8');

function ascii(bytes: Uint8Array, offset: number, text: string): boolean {
  if (bytes.length < offset + text.length) return false;
  for (let i = 0; i < text.length; i += 1)
    if (bytes[offset + i] !== text.charCodeAt(i)) return false;
  return true;
}

function looksLikeSvg(bytes: Uint8Array, pathHint: boolean): boolean {
  const lower = lenientUtf8.decode(bytes.subarray(0, SVG_WINDOW)).toLowerCase();
  const idx = lower.indexOf('<svg');
  if (idx === -1) return false;
  const next = lower.charAt(idx + 4);
  if (next !== '' && !/[\s>/:]/.test(next)) return false;
  if (pathHint) return true;
  // Without a path hint the document prolog may only hold an XML declaration, comments, a doctype (possibly with an
  // internal subset in brackets) or whitespace.
  const prolog = lower
    .slice(0, idx)
    .replace(/<\?xml[\s\S]*?\?>/g, '')
    .replace(/<!--[\s\S]*?-->/g, '')
    .replace(/<!doctype(?:[^>[]|\[[\s\S]*?])*>/g, '')
    .trim();
  return prolog === '';
}

/**
 * Returns the image MIME type of a buffer by its magic number (PNG, JPEG, GIF, WebP, AVIF, TIFF, BMP, ICO), or
 * `image/svg+xml` for SVG markup, or `undefined` for anything else. `path` is only used to accept an SVG root
 * element after other markup when the file is named `*.svg`; extensionless or mislabelled raster images are still
 * recognised by content.
 */
export function sniffMime(bytes: Uint8Array, path?: string): string | undefined {
  if (startsWithBytes(bytes, 0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a)) return 'image/png';
  if (startsWithBytes(bytes, 0xff, 0xd8, 0xff)) return 'image/jpeg';
  if (ascii(bytes, 0, 'GIF87a') || ascii(bytes, 0, 'GIF89a')) return 'image/gif';
  if (ascii(bytes, 0, 'RIFF') && ascii(bytes, 8, 'WEBP')) return 'image/webp';
  if (ascii(bytes, 4, 'ftyp') && (ascii(bytes, 8, 'avif') || ascii(bytes, 8, 'avis')))
    return 'image/avif';
  if (
    startsWithBytes(bytes, 0x49, 0x49, 0x2a, 0x00) ||
    startsWithBytes(bytes, 0x4d, 0x4d, 0x00, 0x2a)
  ) {
    return 'image/tiff';
  }
  if (ascii(bytes, 0, 'BM') && bytes.length >= 18) {
    const dib = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getUint32(14, true);
    if (BMP_DIB_SIZES.has(dib)) return 'image/bmp';
  }
  if (
    startsWithBytes(bytes, 0x00, 0x00, 0x01, 0x00) &&
    bytes.length >= 6 &&
    ((bytes[4] ?? 0) | ((bytes[5] ?? 0) << 8)) > 0
  ) {
    return 'image/x-icon';
  }
  // `.svgz` is gzip-compressed and would never contain readable markup.
  const svgPath = path !== undefined && /\.svg$/i.test(path);
  if (!bytes.subarray(0, SVG_WINDOW).includes(0) && looksLikeSvg(bytes, svgPath))
    return 'image/svg+xml';
  return undefined;
}
