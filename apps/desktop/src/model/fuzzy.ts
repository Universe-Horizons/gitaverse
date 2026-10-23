// Fuzzy matcher for the command palette: subsequence match, consecutive and word-start bonuses.

/** Score of `query` against `text`, or null if `query` is not a subsequence. Whitespace in the query is ignored. */
export function fuzzyScore(text: string, query: string): number | null {
  const q = query.toLowerCase().replace(/\s+/g, '');
  if (!q) return 0;
  const t = text.toLowerCase();
  let i = 0;
  let score = 0;
  let last = -2;
  for (let k = 0; k < t.length && i < q.length; k++) {
    if (t[k] !== q[i]) continue;
    const prev = k === 0 ? ' ' : t[k - 1];
    score += (k === last + 1 ? 3 : 1) + (prev === ' ' || prev === '/' ? 2 : 0);
    last = k;
    i++;
  }
  return i === q.length ? score : null;
}

/** Items matching the query, best first (stable for ties); all items in order when the query is empty. */
export function fuzzyFilter<T>(
  items: readonly T[],
  query: string,
  label: (item: T) => string,
  limit = 14,
): T[] {
  const empty = !query.replace(/\s+/g, '');
  const scored: { item: T; score: number; idx: number }[] = [];
  items.forEach((item, idx) => {
    const score = fuzzyScore(label(item), query);
    if (score !== null) scored.push({ item, score, idx });
  });
  if (!empty) scored.sort((a, b) => b.score - a.score || a.idx - b.idx);
  return scored.slice(0, limit).map((x) => x.item);
}
