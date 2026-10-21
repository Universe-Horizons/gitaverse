/**
 * Fuzzy matching for the command palette: case-insensitive subsequence matching with an
 * fzf-style score (word boundaries, camelCase, consecutive runs, basename preference) and the
 * matched ranges for highlighting. Pure and deterministic: the same inputs always give the
 * same score and ranges.
 *
 * Text is compared per UTF-16 code unit after a per-code-point lower-casing that never changes
 * the text length (see {@link foldText}), so ranges index the original string directly.
 */

/** A half-open range `[start, end)` of UTF-16 code unit offsets. */
export type MatchRange = readonly [start: number, end: number];

/** The outcome of a successful match. */
export interface FuzzyMatch {
  readonly score: number;
  /** Merged, sorted, non-overlapping ranges of the matched characters of the text. */
  readonly ranges: readonly MatchRange[];
}

/** Longest token (in code units) that is matched; longer queries are truncated. */
export const maxTokenLength = 64;
/** Most tokens of a query that are used; the rest is ignored. */
export const maxTokens = 8;
/** Texts longer than this are scored greedily instead of with the dynamic program. */
export const maxDpLength = 256;

const scoreMatch = 16;
const gapPenalty = 3;
const leadingPenalty = 1;
const leadingPenaltyCap = 10;
const consecutiveBonus = 6;
const exactCaseBonus = 1;
const nameBonus = 2;
const exactBonus = 120;
const prefixBonus = 40;

const NEG = -0x3fffffff;
const noPositions: number[] = [];

/**
 * Lower-cases `s` per code point, keeping a code point unchanged when its lower-case form has a
 * different length (so `folded.length === s.length` always holds).
 */
export function foldText(s: string): string {
  let ascii = true;
  for (let i = 0; i < s.length; i++) {
    if (s.charCodeAt(i) > 0x7f) {
      ascii = false;
      break;
    }
  }
  if (ascii) return s.toLowerCase();
  let out = '';
  for (const ch of s) {
    const low = ch.toLowerCase();
    out += low.length === ch.length ? low : ch;
  }
  return out;
}

/** The tokens of a query: whitespace-separated, folded, at most {@link maxTokens}. */
export function queryTokens(query: string): readonly { raw: string; folded: string }[] {
  const out: { raw: string; folded: string }[] = [];
  for (const part of query.normalize('NFC').split(/\s+/)) {
    if (part === '') continue;
    const raw = part.length > maxTokenLength ? part.slice(0, maxTokenLength) : part;
    out.push({ raw, folded: foldText(raw) });
    if (out.length >= maxTokens) break;
  }
  return out;
}

function isLower(c: number): boolean {
  return c >= 97 && c <= 122;
}
function isUpper(c: number): boolean {
  return c >= 65 && c <= 90;
}
function isDigit(c: number): boolean {
  return c >= 48 && c <= 57;
}
function isWordChar(c: number): boolean {
  return isLower(c) || isUpper(c) || isDigit(c) || c > 0x7f;
}

/** Bonus for a match at `j`, by the character class transition from `j - 1`. */
function boundaryBonus(text: string, j: number): number {
  if (j === 0) return 10;
  const prev = text.charCodeAt(j - 1);
  const cur = text.charCodeAt(j);
  if (prev === 47 || prev === 92) return 10; // / and \
  if (!isWordChar(prev)) return isWordChar(cur) ? 8 : 0;
  if (isLower(prev) && isUpper(cur)) return 7;
  if (!isDigit(prev) && isDigit(cur)) return 4;
  return 0;
}

/** Index where the last path segment of `text` starts (0 when it has no separator). */
export function nameStartOf(text: string): number {
  return Math.max(text.lastIndexOf('/'), text.lastIndexOf('\\')) + 1;
}

/** Whether `needle` is a subsequence of `hay` (both folded). */
export function isSubsequence(needle: string, hay: string): boolean {
  let from = 0;
  for (const ch of needle) {
    const at = hay.indexOf(ch, from);
    if (at < 0) return false;
    from = at + 1;
  }
  return true;
}

/** Reusable dynamic-programming buffers (single-threaded use). */
let matrix = new Int32Array(0);
let from = new Int16Array(0);
const bonuses = new Int16Array(maxDpLength);

function ensure(size: number): void {
  if (matrix.length < size) {
    matrix = new Int32Array(size);
    from = new Int16Array(size);
  }
}

/**
 * Scores one token against one text.
 *
 * @param text The original text (used for case and boundary information).
 * @param folded `foldText(text)`.
 * @param token The query token, original and folded.
 * @param nameStart Where the basename starts (characters from there get a small bonus).
 * @returns the score and the matched code unit offsets, or `undefined` when the token is not a
 *   subsequence of the text.
 */
export function matchToken(
  text: string,
  folded: string,
  token: { readonly raw: string; readonly folded: string },
  nameStart: number,
  wantPositions = true,
): { score: number; positions: number[] } | undefined {
  const m = token.folded.length;
  const n = folded.length;
  if (m === 0 || m > n || !isSubsequence(token.folded, folded)) return undefined;
  const result =
    n <= maxDpLength
      ? dp(text, folded, token, nameStart, wantPositions)
      : greedy(text, folded, token, nameStart, wantPositions);
  if (result === undefined) return undefined;
  let score = result.score;
  if (n === m && folded === token.folded) score += exactBonus;
  else if (folded.startsWith(token.folded)) score += prefixBonus;
  else if (nameStart > 0 && folded.startsWith(token.folded, nameStart)) score += prefixBonus;
  return { score, positions: result.positions };
}

function charBonus(text: string, j: number, nameStart: number): number {
  return boundaryBonus(text, j) + (j >= nameStart ? nameBonus : 0);
}

function dp(
  text: string,
  folded: string,
  token: { readonly raw: string; readonly folded: string },
  nameStart: number,
  wantPositions: boolean,
): { score: number; positions: number[] } | undefined {
  const q = token.folded;
  const m = q.length;
  const n = folded.length;
  ensure(m * n);
  for (let j = 0; j < n; j++) bonuses[j] = charBonus(text, j, nameStart);
  for (let i = 0; i < m; i++) {
    const qc = q.charCodeAt(i);
    const exactQ = token.raw.charCodeAt(i);
    const row = i * n;
    let run = NEG;
    let runAt = -1;
    for (let j = 0; j < n; j++) {
      if (i > 0 && j > 0) {
        // `run` covers matches of q[i-1] at k <= j-2 (the adjacent k = j-1 is handled below),
        // discounted by one gap penalty per skipped character except the one applied at use.
        if (run > NEG) run -= gapPenalty;
        const candidate = j >= 2 ? (matrix[row - n + j - 2] ?? NEG) : NEG;
        if (candidate > NEG && candidate >= run) {
          run = candidate;
          runAt = j - 2;
        }
      }
      if (folded.charCodeAt(j) !== qc) {
        matrix[row + j] = NEG;
        from[row + j] = -1;
        continue;
      }
      const base =
        scoreMatch + (bonuses[j] ?? 0) + (text.charCodeAt(j) === exactQ ? exactCaseBonus : 0);
      if (i === 0) {
        matrix[row + j] = base - Math.min(j, leadingPenaltyCap) * leadingPenalty;
        from[row + j] = -1;
        continue;
      }
      let best = NEG;
      let bestFrom = -1;
      if (j > 0) {
        const adj = matrix[row - n + j - 1] ?? NEG;
        if (adj > NEG) {
          best = adj + consecutiveBonus;
          bestFrom = j - 1;
        }
      }
      if (run > NEG && run - gapPenalty > best) {
        best = run - gapPenalty;
        bestFrom = runAt;
      }
      if (best > NEG) {
        matrix[row + j] = base + best;
        from[row + j] = bestFrom;
      } else {
        matrix[row + j] = NEG;
        from[row + j] = -1;
      }
    }
  }
  const last = (m - 1) * n;
  let bestScore = NEG;
  let bestJ = -1;
  for (let j = 0; j < n; j++) {
    const v = matrix[last + j] ?? NEG;
    if (v > bestScore) {
      bestScore = v;
      bestJ = j;
    }
  }
  if (bestJ < 0) return undefined;
  if (!wantPositions) return { score: bestScore, positions: noPositions };
  const positions: number[] = new Array<number>(m);
  let j = bestJ;
  for (let i = m - 1; i >= 0; i--) {
    positions[i] = j;
    j = from[i * n + j] ?? -1;
  }
  return { score: bestScore, positions };
}

/** Leftmost-greedy scoring of long texts (no dynamic program). */
function greedy(
  text: string,
  folded: string,
  token: { readonly raw: string; readonly folded: string },
  nameStart: number,
  wantPositions: boolean,
): { score: number; positions: number[] } | undefined {
  const q = token.folded;
  const positions: number[] = [];
  let at = -1;
  let score = 0;
  for (let i = 0; i < q.length; i++) {
    const next = folded.indexOf(q.charAt(i), at + 1);
    if (next < 0) return undefined;
    score += scoreMatch + charBonus(text, next, nameStart);
    if (text.charCodeAt(next) === token.raw.charCodeAt(i)) score += exactCaseBonus;
    if (i === 0) score -= Math.min(next, leadingPenaltyCap) * leadingPenalty;
    else if (next === at + 1) score += consecutiveBonus;
    else score -= (next - at - 1) * gapPenalty;
    if (wantPositions) positions.push(next);
    at = next;
  }
  return { score, positions };
}

/** Merges sorted-or-not code unit positions into half-open ranges. */
export function rangesOf(positions: readonly number[]): MatchRange[] {
  const sorted = [...new Set(positions)].sort((a, b) => a - b);
  const out: [number, number][] = [];
  for (const p of sorted) {
    const lastRange = out[out.length - 1];
    if (lastRange?.[1] === p) lastRange[1] = p + 1;
    else out.push([p, p + 1]);
  }
  return out;
}

/**
 * Matches every token of `tokens` against `text` (all must match; their scores add up).
 *
 * @returns `undefined` when some token does not match.
 */
export function fuzzyMatch(
  text: string,
  tokens: readonly { readonly raw: string; readonly folded: string }[],
  folded: string = foldText(text),
  withRanges = true,
): FuzzyMatch | undefined {
  if (tokens.length === 0) return { score: 0, ranges: [] };
  const nameStart = nameStartOf(text);
  let score = 0;
  const positions: number[] = [];
  for (const t of tokens) {
    const r = matchToken(text, folded, t, nameStart, withRanges);
    if (r === undefined) return undefined;
    score += r.score;
    if (withRanges) positions.push(...r.positions);
  }
  return { score, ranges: withRanges ? rangesOf(positions) : [] };
}
