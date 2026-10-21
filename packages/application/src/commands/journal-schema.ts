/**
 * The persisted undo journal: one JSON object per line, schema version per line, numbered
 * migrations and the replay that turns lines into journal entries.
 *
 * Schema 2 (current):
 * - `{ v, kind: 'header', repo, worktree }` — first line of every segment;
 * - `{ v, kind: 'entry', id, at, type, params, description, touches, snapshot, snapshotCommit?,
 *     result, after }` — a journaled command;
 * - `{ v, kind: 'undone', id, at }` and `{ v, kind: 'redone', id, at, after?, snapshot?,
 *     snapshotCommit? }` — undo/redo markers (a redo that re-executed records its new state).
 *
 * Schema 1 (written by the application-testing fixtures before this module existed) has no
 * `after` state; migrated entries get `after: null` and cannot be undone (no CAS data).
 */
import { z } from 'zod';

import { changeAreas, type ChangeArea } from '@git-averse/domain';
import { ok, type Message, type Result } from '@git-averse/kernel';

import { fail } from './internal/support.js';
import type { JournalEntry, RecordedHead, RecordedState } from './types.js';

/** The schema version this code writes. */
export const journalSchemaVersion = 2;

const message = z.object({
  key: z.string(),
  fallback: z.string(),
  params: z.record(z.union([z.string(), z.number()])).optional(),
});
const recordedState = z.object({
  head: z.object({
    kind: z.enum(['branch', 'detached', 'unborn']),
    ref: z.string().optional(),
    oid: z.string().optional(),
  }),
  refs: z.record(z.string().nullable()),
  indexTree: z.string().optional(),
});
const area = z.enum(changeAreas);

const headerLine = z.object({
  v: z.literal(2),
  kind: z.literal('header'),
  repo: z.string(),
  worktree: z.string(),
});
const entryLine = z.object({
  v: z.literal(2),
  kind: z.literal('entry'),
  id: z.string().min(1),
  at: z.number(),
  type: z.string().min(1),
  params: z.unknown(),
  description: message,
  touches: z.array(area),
  snapshot: z.string().nullable(),
  snapshotCommit: z.string().optional(),
  result: z.unknown(),
  after: recordedState.nullable(),
});
const undoneLine = z.object({
  v: z.literal(2),
  kind: z.literal('undone'),
  id: z.string(),
  at: z.number(),
});
const redoneLine = z.object({
  v: z.literal(2),
  kind: z.literal('redone'),
  id: z.string(),
  at: z.number(),
  after: recordedState.optional(),
  snapshot: z.string().optional(),
  snapshotCommit: z.string().optional(),
});

/** One line of the current schema. */
export const journalLineSchema = z.discriminatedUnion('kind', [
  headerLine,
  entryLine,
  undoneLine,
  redoneLine,
]);
export type JournalLine = z.infer<typeof journalLineSchema>;

type Raw = Record<string, unknown>;

type ParsedMessage = z.infer<typeof message>;
type ParsedState = z.infer<typeof recordedState>;

/** Drops `undefined` optionals (zod output) for `exactOptionalPropertyTypes` records. */
export function toMessage(m: ParsedMessage): Message {
  return m.params === undefined
    ? { key: m.key, fallback: m.fallback }
    : { key: m.key, fallback: m.fallback, params: m.params };
}

/** {@link toMessage} for recorded states. */
export function toRecordedState(s: ParsedState): RecordedState {
  const head: RecordedHead = {
    kind: s.head.kind,
    ...(s.head.ref === undefined ? {} : { ref: s.head.ref }),
    ...(s.head.oid === undefined ? {} : { oid: s.head.oid }),
  };
  return {
    head,
    refs: s.refs,
    ...(s.indexTree === undefined ? {} : { indexTree: s.indexTree }),
  };
}

/**
 * Migrations: `migrations[n]` turns a schema-`n` line into a schema-`n + 1` line. Applied in
 * sequence to every line older than {@link journalSchemaVersion}.
 */
export const journalMigrations: Readonly<Record<number, (line: Raw) => Raw>> = {
  1: (line) => (line['kind'] === 'entry' ? { ...line, v: 2, after: null } : { ...line, v: 2 }),
};

const isRecord = (x: unknown): x is Raw => typeof x === 'object' && x !== null && !Array.isArray(x);

/** Why a line was dropped by {@link parseJournal}. */
export interface DroppedLine {
  readonly line: number;
  readonly reason: 'json' | 'schema';
}

/** Parsed journal text. */
export interface ParsedJournal {
  readonly lines: readonly JournalLine[];
  readonly dropped: readonly DroppedLine[];
  /** True when at least one line was migrated from an older schema. */
  readonly migrated: boolean;
}

/**
 * Parses and migrates journal lines. A torn last line (crash during append) and lines that are
 * not valid (corruption) are dropped and reported; a line from a newer schema is an
 * `Err(ParseError)`, so this version never rewrites or appends to a journal it cannot read.
 */
export function parseJournal(lines: readonly string[]): Result<ParsedJournal> {
  const out: JournalLine[] = [];
  const dropped: DroppedLine[] = [];
  let migrated = false;
  for (const [i, text] of lines.entries()) {
    if (text.trim() === '') continue;
    let json: unknown;
    try {
      json = JSON.parse(text);
    } catch {
      dropped.push({ line: i + 1, reason: 'json' });
      continue;
    }
    if (!isRecord(json) || typeof json['v'] !== 'number' || !Number.isInteger(json['v'])) {
      dropped.push({ line: i + 1, reason: 'schema' });
      continue;
    }
    let v = json['v'];
    if (v > journalSchemaVersion) {
      return fail(
        'ParseError',
        'journal.newerVersion',
        'The undo journal was written by a newer version of the application.',
        { version: v },
      );
    }
    let raw: Raw = json;
    for (; v < journalSchemaVersion; v++) {
      const step = journalMigrations[v];
      if (step === undefined) break;
      raw = step(raw);
      migrated = true;
    }
    const parsed = journalLineSchema.safeParse(raw);
    if (!parsed.success) {
      dropped.push({ line: i + 1, reason: 'schema' });
      continue;
    }
    out.push(parsed.data);
  }
  return ok({ lines: out, dropped, migrated });
}

/** Header, entries (oldest first, with their undo status) and the redo stack of a journal. */
export interface ReplayedJournal {
  readonly header: { readonly repo: string; readonly worktree: string } | undefined;
  readonly entries: readonly JournalEntry[];
}

interface MutableEntry {
  entry: JournalEntry;
}

/**
 * Replays lines into entries. Undo is a stack: `undone` marks the newest `done` entry, `redone`
 * the oldest `undone` one, and a new entry discards every `undone` entry (the redo branch).
 * Markers that do not fit (unknown id, wrong order) are ignored.
 */
export function replayJournal(lines: readonly JournalLine[]): ReplayedJournal {
  let header: ReplayedJournal['header'];
  let list: MutableEntry[] = [];
  for (const line of lines) {
    switch (line.kind) {
      case 'header':
        header ??= { repo: line.repo, worktree: line.worktree };
        break;
      case 'entry': {
        list = list.filter((m) => m.entry.status === 'done');
        const touches: readonly ChangeArea[] = line.touches;
        list.push({
          entry: {
            id: line.id,
            at: line.at,
            type: line.type,
            params: line.params,
            description: toMessage(line.description),
            touches,
            snapshot: line.snapshot,
            ...(line.snapshotCommit === undefined ? {} : { snapshotCommit: line.snapshotCommit }),
            result: line.result,
            after: line.after === null ? null : toRecordedState(line.after),
            status: 'done',
          },
        });
        break;
      }
      case 'undone': {
        const top = [...list].reverse().find((m) => m.entry.status === 'done');
        if (top?.entry.id === line.id) top.entry = { ...top.entry, status: 'undone' };
        break;
      }
      case 'redone': {
        const next = list.find((m) => m.entry.status === 'undone');
        if (next?.entry.id !== line.id) break;
        const after: RecordedState | null =
          line.after === undefined ? next.entry.after : toRecordedState(line.after);
        next.entry = {
          ...next.entry,
          status: 'done',
          after,
          ...(line.snapshot === undefined ? {} : { snapshot: line.snapshot }),
          ...(line.snapshotCommit === undefined ? {} : { snapshotCommit: line.snapshotCommit }),
        };
        break;
      }
    }
  }
  return { header, entries: list.map((m) => m.entry) };
}
