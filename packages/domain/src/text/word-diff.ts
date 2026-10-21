/** Token-level (word or character) diff built on Myers, with a pluggable tokenizer strategy. */

import { myersDiff } from './myers.js';

export interface WordDiffSegment {
  readonly kind: 'equal' | 'add' | 'del';
  readonly text: string;
}

/** `word` (default) tokenises into words, whitespace runs and single punctuation; `char` into code points. */
export interface WordDiffOptions {
  readonly tokenizer?: 'word' | 'char';
}

type Tokenizer = (text: string) => string[];

const WORD_TOKEN = /[\p{L}\p{N}\p{M}_]+|\s+|[^]/gu;
const CHAR_TOKEN = /[^]/gu;

const tokenizers: Readonly<Record<'word' | 'char', Tokenizer>> = {
  word: (t) => t.match(WORD_TOKEN) ?? [],
  char: (t) => t.match(CHAR_TOKEN) ?? [],
};

/** Inputs at least this long are first aligned line by line (cheap) so tokenising only covers changed regions. */
const LINE_ANCHOR_THRESHOLD = 100_000;

/** An unchanged stretch (`equal` non-empty) or a change holding its deleted and added text. */
interface Block {
  equal: string;
  del: string;
  add: string;
}

function intern(tokens: readonly string[], table: Map<string, number>): Int32Array {
  const ids = new Int32Array(tokens.length);
  for (let i = 0; i < tokens.length; i += 1) {
    const token = tokens[i] ?? '';
    let id = table.get(token);
    if (id === undefined) {
      id = table.size;
      table.set(token, id);
    }
    ids[i] = id;
  }
  return ids;
}

/**
 * Diffs two strings token by token. Concatenating `equal` and `del` segments gives `a`; `equal` and `add` gives `b`.
 * Adjacent segments of one kind are merged; within a change, deletions precede additions; in word mode, whitespace
 * between two changes is folded into them. Extremely divergent inputs (edit distance beyond an internal bound, or a
 * changed region of 100k+ characters in a line-anchored diff) degrade to one `del` plus one `add` for the divergent
 * middle, so the result is always valid and the cost stays bounded.
 */
export function wordDiff(a: string, b: string, opts?: WordDiffOptions): readonly WordDiffSegment[] {
  if (a === b) return a === '' ? [] : [{ kind: 'equal', text: a }];
  const name = opts?.tokenizer ?? 'word';
  if (a.length + b.length < LINE_ANCHOR_THRESHOLD) return diffTokens(a, b, name);
  return diffAnchoredByLines(a, b, name);
}

function splitLines(text: string): string[] {
  return text.match(/[^\n]*\n|[^\n]+/g) ?? [];
}

function appendSegment(out: WordDiffSegment[], seg: WordDiffSegment): void {
  const last = out[out.length - 1];
  if (last?.kind === seg.kind) out[out.length - 1] = { kind: seg.kind, text: last.text + seg.text };
  else out.push(seg);
}

function diffAnchoredByLines(
  a: string,
  b: string,
  name: 'word' | 'char',
): readonly WordDiffSegment[] {
  const la = splitLines(a);
  const lb = splitLines(b);
  const table = new Map<string, number>();
  const runs = myersDiff(intern(la, table), intern(lb, table));
  const out: WordDiffSegment[] = [];
  let pendingA = '';
  let pendingB = '';
  const flush = (): void => {
    if (pendingA === '' && pendingB === '') return;
    if (pendingA.length + pendingB.length < LINE_ANCHOR_THRESHOLD) {
      for (const seg of diffTokens(pendingA, pendingB, name)) appendSegment(out, seg);
    } else {
      // A region this large (typically the whole middle after the line pass hit its edit bound) would take hundreds
      // of milliseconds to tokenise only to exceed the bound again; report it coarsely right away.
      if (pendingA !== '') appendSegment(out, { kind: 'del', text: pendingA });
      if (pendingB !== '') appendSegment(out, { kind: 'add', text: pendingB });
    }
    pendingA = '';
    pendingB = '';
  };
  for (const run of runs) {
    if (run.op === 'equal') {
      flush();
      appendSegment(out, {
        kind: 'equal',
        text: la.slice(run.aStart, run.aStart + run.length).join(''),
      });
    } else if (run.op === 'del') pendingA += la.slice(run.aStart, run.aStart + run.length).join('');
    else pendingB += lb.slice(run.bStart, run.bStart + run.length).join('');
  }
  flush();
  return out;
}

function diffTokens(
  a: string,
  b: string,
  tokenizerName: 'word' | 'char',
): readonly WordDiffSegment[] {
  if (a === b) return a === '' ? [] : [{ kind: 'equal', text: a }];
  const tokenize = tokenizers[tokenizerName];
  const ta = tokenize(a);
  const tb = tokenize(b);
  const table = new Map<string, number>();
  const runs = myersDiff(intern(ta, table), intern(tb, table));
  // Group runs into blocks. Runs alternate between equal stretches and change regions (dels then adds), so the
  // resulting blocks alternate too.
  const blocks: Block[] = [];
  for (const run of runs) {
    const source = run.op === 'add' ? tb : ta;
    const from = run.op === 'add' ? run.bStart : run.aStart;
    const text = source.slice(from, from + run.length).join('');
    const last = blocks[blocks.length - 1];
    if (run.op === 'equal') blocks.push({ equal: text, del: '', add: '' });
    else if (last?.equal === '') last[run.op] += text;
    else
      blocks.push({
        equal: '',
        del: run.op === 'del' ? text : '',
        add: run.op === 'add' ? text : '',
      });
  }
  // Semantic cleanup (word mode): whitespace-only unchanged text between two changes is folded into the change, so
  // `del "b" add "x" eq " " del "c" add "y"` reads as one replacement rather than a fragmented diff.
  const merged: Block[] = [];
  for (let i = 0; i < blocks.length; i += 1) {
    const block = blocks[i];
    if (block === undefined) continue;
    const prev = merged[merged.length - 1];
    const next = blocks[i + 1];
    if (
      tokenizerName === 'word' &&
      block.equal !== '' &&
      block.equal.trim() === '' &&
      prev?.equal === '' &&
      next?.equal === ''
    ) {
      prev.del += block.equal + next.del;
      prev.add += block.equal + next.add;
      i += 1;
    } else merged.push({ ...block });
  }
  const out: WordDiffSegment[] = [];
  for (const block of merged) {
    if (block.equal !== '') out.push({ kind: 'equal', text: block.equal });
    if (block.del !== '') out.push({ kind: 'del', text: block.del });
    if (block.add !== '') out.push({ kind: 'add', text: block.add });
  }
  return out;
}
