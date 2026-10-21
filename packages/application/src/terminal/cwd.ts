/**
 * Working-directory tracking from the shell's own reports: OSC 7 (`ESC ] 7 ; file://host/path`)
 * and the ConPTY/Windows Terminal form OSC 9;9 (`ESC ] 9 ; 9 ; path`), terminated by BEL or
 * `ESC \`. The output itself is never modified.
 */
import { parseRepoPath } from '@git-averse/domain';

/** Longest path accepted, and longest unterminated sequence held between chunks. */
export const maxCwdLength = 4096;

// Matching terminal escape sequences needs control characters.
/* eslint-disable no-control-regex */
const osc = /\x1b\](7|9;9);([^\x07\x1b]*)(?:\x07|\x1b\\)/g;
// A sequence cut by the end of a chunk: ESC, ESC ], or ESC ] payload (optionally + ESC).
const partial = /\x1b(?:\](?:[^\x07\x1b]*\x1b?)?)?$/;
const control = /[\x00-\x1f\x7f]/;
/* eslint-enable no-control-regex */

/** Extracts the absolute directory from an OSC payload, or `undefined` when unusable. */
export function parseCwdPayload(kind: '7' | '9;9', payload: string): string | undefined {
  if (payload.length === 0 || payload.length > maxCwdLength) return undefined;
  let path: string;
  if (kind === '7') {
    if (!payload.startsWith('file://')) return undefined;
    const rest = payload.slice('file://'.length);
    const slash = rest.indexOf('/');
    if (slash < 0) return undefined;
    try {
      path = decodeURIComponent(rest.slice(slash));
    } catch {
      return undefined;
    }
    // `/C:/Users/x` is how file URIs spell a Windows drive path.
    if (/^\/[A-Za-z]:[\\/]/.test(path)) path = path.slice(1);
  } else {
    path =
      payload.length >= 2 && payload.startsWith('"') && payload.endsWith('"')
        ? payload.slice(1, -1)
        : payload;
  }
  if (path.length === 0 || control.test(path)) return undefined;
  const parsed = parseRepoPath(path);
  return parsed.ok ? parsed.value : undefined;
}

/** Incremental scanner; sequences split across chunks are reassembled. */
export class CwdTracker {
  #pending = '';

  /** Feeds a chunk; returns the last directory reported in it, if any. */
  feed(chunk: string): string | undefined {
    const text = this.#pending + chunk;
    this.#pending = '';
    let last: string | undefined;
    let end = 0;
    osc.lastIndex = 0;
    for (let m = osc.exec(text); m !== null; m = osc.exec(text)) {
      end = m.index + m[0].length;
      const cwd = parseCwdPayload(m[1] === '7' ? '7' : '9;9', m[2] ?? '');
      if (cwd !== undefined) last = cwd;
    }
    const tail = text.slice(end);
    const p = partial.exec(tail);
    if (p !== null) {
      const held = tail.slice(p.index);
      if (held.length <= maxCwdLength + 16) this.#pending = held;
    }
    return last;
  }
}
