/**
 * JSONL undo-journal fixtures, one array of lines per scenario.
 *
 * The authoritative journal schema belongs to the command pipeline (M-18, `UndoJournal`). Until
 * it exists this module defines the persisted shape the fixtures follow (`journalSchemaVersion`)
 * and a strict line parser, so tests can check that every fixture parses; M-18 should keep these
 * fixtures in step with its schema (and may add migration fixtures under new keys).
 *
 * Line format: one JSON object per line. The first line is a header
 * `{ "v": 1, "kind": "header", "repo": <identity>, "worktree": <name> }`; later lines are entries
 * `{ "v": 1, "kind": "entry", "id", "at", "type", "params", "description", "touches",
 *    "snapshot", "result" }` or markers `{ "v": 1, "kind": "undone" | "redone", "id", "at" }`.
 */
import { AppError, err, ok, type Result } from '@git-averse/kernel';

/** The journal schema version the fixtures and `parseJournalLines` implement. */
export const journalSchemaVersion = 1;

/** A parsed journal line. */
export type JournalLine =
  | {
      readonly kind: 'header';
      readonly v: number;
      readonly repo: string;
      readonly worktree: string;
    }
  | {
      readonly kind: 'entry';
      readonly v: number;
      readonly id: string;
      readonly at: number;
      readonly type: string;
      readonly params: unknown;
      readonly description: { readonly key: string; readonly fallback: string };
      readonly touches: readonly string[];
      readonly snapshot: string;
      readonly result: unknown;
    }
  | {
      readonly kind: 'undone' | 'redone';
      readonly v: number;
      readonly id: string;
      readonly at: number;
    };

function bad(line: number, why: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'testing.journal.invalidLine',
      fallback: `Journal line ${String(line)} is invalid: ${why}`,
      params: { line },
    },
  });
}

const isObject = (x: unknown): x is Record<string, unknown> =>
  typeof x === 'object' && x !== null && !Array.isArray(x);
const isString = (x: unknown): x is string => typeof x === 'string';
const isNumber = (x: unknown): x is number => typeof x === 'number' && Number.isFinite(x);

function parseLine(raw: unknown, n: number): Result<JournalLine> {
  if (!isObject(raw)) return err(bad(n, 'not an object'));
  if (raw['v'] !== journalSchemaVersion)
    return err(bad(n, `unsupported version ${String(raw['v'])}`));
  const v = journalSchemaVersion;
  switch (raw['kind']) {
    case 'header': {
      const { repo, worktree } = raw;
      if (!isString(repo) || !isString(worktree))
        return err(bad(n, 'header needs repo and worktree'));
      return ok({ kind: 'header', v, repo, worktree });
    }
    case 'entry': {
      const { id, at, type, description, touches, snapshot } = raw;
      if (!isString(id) || !isNumber(at) || !isString(type) || !isString(snapshot)) {
        return err(bad(n, 'entry needs id, at, type and snapshot'));
      }
      if (
        !isObject(description) ||
        !isString(description['key']) ||
        !isString(description['fallback'])
      ) {
        return err(bad(n, 'entry needs a description'));
      }
      if (!Array.isArray(touches) || !touches.every(isString)) {
        return err(bad(n, 'entry needs touches'));
      }
      return ok({
        kind: 'entry',
        v,
        id,
        at,
        type,
        params: raw['params'],
        description: { key: description['key'], fallback: description['fallback'] },
        // `every(isString)` above established the element type.
        touches: touches,
        snapshot,
        result: raw['result'],
      });
    }
    case 'undone':
    case 'redone': {
      const { id, at } = raw;
      if (!isString(id) || !isNumber(at)) return err(bad(n, 'marker needs id and at'));
      return ok({ kind: raw['kind'], v, id, at });
    }
    default:
      return err(bad(n, 'unknown kind'));
  }
}

/**
 * Parses journal lines. The first line must be a header. A torn final line (a crash mid-append:
 * no closing brace) is dropped, as `DocumentStorePort.readLines` does; a bad earlier line is an
 * `Err(ParseError)`.
 */
export function parseJournalLines(lines: readonly string[]): Result<readonly JournalLine[]> {
  const out: JournalLine[] = [];
  let lastText = lines.length - 1;
  while (lastText >= 0 && lines[lastText]?.trim() === '') lastText--;
  for (const [i, text] of lines.entries()) {
    const n = i + 1;
    if (text.trim() === '') continue;
    let json: unknown;
    try {
      json = JSON.parse(text);
    } catch {
      if (i === lastText) break;
      return err(bad(n, 'not JSON'));
    }
    const parsed = parseLine(json, n);
    if (!parsed.ok) return parsed;
    if (out.length === 0 && parsed.value.kind !== 'header') return err(bad(n, 'missing header'));
    if (out.length > 0 && parsed.value.kind === 'header') return err(bad(n, 'second header'));
    out.push(parsed.value);
  }
  return ok(out);
}

const J = (o: object): string => JSON.stringify(o);
const header = (worktree = 'main') => J({ v: 1, kind: 'header', repo: 'fixture-repo', worktree });
const entry = (id: string, at: number, type: string, params: object, touches: string[]) =>
  J({
    v: 1,
    kind: 'entry',
    id,
    at,
    type,
    params,
    description: { key: `command.${type}`, fallback: `Run ${type}` },
    touches,
    snapshot: `${'0'.repeat(39)}${id.slice(-1)}`,
    result: { ok: true },
  });
const marker = (kind: 'undone' | 'redone', id: string, at: number) => J({ v: 1, kind, id, at });

/** Journals by scenario; every array is a valid JSONL document (one string per line). */
export const journalFixtures: Record<string, readonly string[]> = {
  empty: [header()],
  single: [
    header(),
    entry('op-1', 1_700_000_000_000, 'commit', { message: 'first' }, ['head', 'refs', 'index']),
  ],
  'undo-redo': [
    header(),
    entry('op-1', 1_700_000_000_000, 'commit', { message: 'first' }, ['head', 'refs', 'index']),
    entry('op-2', 1_700_000_001_000, 'branch.create', { name: 'feature' }, ['refs']),
    marker('undone', 'op-2', 1_700_000_002_000),
    marker('redone', 'op-2', 1_700_000_003_000),
  ],
  'unicode-and-spaces': [
    header('wt with space'),
    entry(
      'op-1',
      1_700_000_000_000,
      'commit',
      { message: 'Änderung \u{1F600} "quoted"\nsecond line' },
      ['head'],
    ),
  ],
  'torn-last-line': [
    header(),
    entry('op-1', 1_700_000_000_000, 'commit', { message: 'first' }, ['head']),
    '{"v":1,"kind":"entry","id":"op-2","at":17000',
  ],
};
