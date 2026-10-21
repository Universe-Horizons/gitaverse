/**
 * Pure parsers of the rewrite engine: unmerged index entries (`git ls-files -u -z`) grouped per
 * path, and `git merge-tree --write-tree -z` output.
 */
import {
  parseOid,
  parseRepoRelativePath,
  type ConflictKind,
  type Oid,
  type RepoRelativePath,
} from '@git-averse/domain';
import { LsFilesParser } from '@git-averse/git-cli-parsers';
import { AppError, err, ok, type Result } from '@git-averse/kernel';

import type { ConflictEntry, ConflictEntryType, MergeMessage, StageInfo } from './types.js';

/** `git status`' classification of an unmerged path by its stage mask (bit 0 = stage 1). */
const kindByMask: readonly (ConflictKind | undefined)[] = [
  undefined,
  'bothDeleted', // 1: base only
  'addedByUs', // 2: ours only
  'deletedByThem', // 1+2
  'addedByThem', // 3: theirs only
  'deletedByUs', // 1+3
  'bothAdded', // 2+3
  'bothModified', // 1+2+3
];

/** The conflict kind of a path that has the given stages. */
export function conflictKindOf(stages: {
  readonly base?: unknown;
  readonly ours?: unknown;
  readonly theirs?: unknown;
}): ConflictKind | undefined {
  const mask =
    (stages.base === undefined ? 0 : 1) +
    (stages.ours === undefined ? 0 : 2) +
    (stages.theirs === undefined ? 0 : 4);
  return kindByMask[mask];
}

/** The object type of a conflicted path from the modes of its stages. */
export function entryTypeOf(stages: readonly (StageInfo | undefined)[]): ConflictEntryType {
  const modes = stages.flatMap((s) => (s === undefined ? [] : [s.mode]));
  if (modes.includes('160000')) return 'submodule';
  if (modes.includes('120000')) return 'symlink';
  return 'file';
}

function parseFailure(what: string, near: string): AppError {
  return AppError.create({
    code: 'ParseError',
    message: {
      key: 'error.rewrite.parse',
      fallback: 'Unexpected output of git {what}.',
      params: { what },
    },
    details: { parser: what, near: near.slice(0, 120) },
  });
}

interface StageSlot {
  path: RepoRelativePath;
  pathLossy: boolean;
  base?: StageInfo;
  ours?: StageInfo;
  theirs?: StageInfo;
}

const slotNames = ['base', 'ours', 'theirs'] as const;

/**
 * Groups stage entries (any order, as `ls-files -u` or merge-tree print them) into one
 * {@link ConflictEntry} per path, in first-seen order.
 *
 * @returns Err with `ParseError` for a stage-0 entry or a stage given twice for one path.
 */
export function groupStages(
  entries: readonly {
    readonly path: RepoRelativePath;
    readonly pathLossy: boolean;
    readonly mode: string;
    readonly oid: Oid;
    readonly stage: number;
  }[],
  what: string,
): Result<readonly ConflictEntry[]> {
  const byPath = new Map<string, StageSlot>();
  for (const e of entries) {
    const slotName = slotNames[e.stage - 1];
    if (slotName === undefined) return err(parseFailure(what, `stage ${String(e.stage)}`));
    let slot = byPath.get(e.path);
    if (slot === undefined) {
      slot = { path: e.path, pathLossy: e.pathLossy };
      byPath.set(e.path, slot);
    }
    if (slot[slotName] !== undefined) return err(parseFailure(what, `duplicate stage ${e.path}`));
    slot[slotName] = { mode: e.mode, oid: e.oid };
  }
  const out: ConflictEntry[] = [];
  for (const slot of byPath.values()) {
    // Every slot has at least one stage (it was created for one), so the kind exists.
    const kind = conflictKindOf(slot) ?? 'bothModified';
    out.push({
      path: slot.path,
      pathLossy: slot.pathLossy,
      kind,
      type: entryTypeOf([slot.base, slot.ours, slot.theirs]),
      ...(slot.base === undefined ? {} : { base: slot.base }),
      ...(slot.ours === undefined ? {} : { ours: slot.ours }),
      ...(slot.theirs === undefined ? {} : { theirs: slot.theirs }),
    });
  }
  return ok(out);
}

/** Parses `git ls-files -u -z` (`mode SP oid SP stage TAB path NUL`) into conflict entries. */
export function parseUnmerged(bytes: Uint8Array): Result<readonly ConflictEntry[]> {
  const parsed = new LsFilesParser({ stage: true }).parseAll(bytes);
  if (!parsed.ok) return parsed;
  const staged: {
    path: RepoRelativePath;
    pathLossy: boolean;
    mode: string;
    oid: Oid;
    stage: number;
  }[] = [];
  for (const e of parsed.value) {
    if (e.mode === undefined || e.oid === undefined || e.stage === undefined) {
      return err(parseFailure('ls-files -u', e.path));
    }
    staged.push({ path: e.path, pathLossy: e.pathLossy, mode: e.mode, oid: e.oid, stage: e.stage });
  }
  return groupStages(staged, 'ls-files -u');
}

const utf8Strict = new TextDecoder('utf-8', { fatal: true });
const utf8Lossy = new TextDecoder('utf-8', { fatal: false });

function decodePath(bytes: Uint8Array): { text: string; lossy: boolean } {
  try {
    return { text: utf8Strict.decode(bytes), lossy: false };
  } catch {
    return { text: utf8Lossy.decode(bytes), lossy: true };
  }
}

/** Splits NUL-terminated tokens; the last token is what follows the final NUL. */
function splitNul(bytes: Uint8Array): Uint8Array[] {
  const out: Uint8Array[] = [];
  let start = 0;
  for (let i = 0; i < bytes.length; i++) {
    if (bytes[i] === 0) {
      out.push(bytes.subarray(start, i));
      start = i + 1;
    }
  }
  out.push(bytes.subarray(start));
  return out;
}

const stageLine = /^([0-7]{6}) ([0-9a-f]{40}|[0-9a-f]{64}) ([1-3])\t/;

/** Parsed `git merge-tree --write-tree -z` output. */
export interface MergeTreeOutput {
  readonly tree: Oid;
  readonly conflicts: readonly ConflictEntry[];
  readonly messages: readonly MergeMessage[];
}

/**
 * Parses `git merge-tree --write-tree -z` (with conflicted file info and messages):
 *
 *     <tree>NUL ( <mode> SP <oid> SP <stage> TAB <path> NUL )* NUL
 *     ( <count> NUL <path> NUL{count} <type> NUL <message> NUL )* [<advice text> NUL]
 *
 * A clean merge prints only `<tree>NUL` (the conflict and message sections are absent).
 */
export function parseMergeTree(bytes: Uint8Array): Result<MergeTreeOutput> {
  const tokens = splitNul(bytes);
  const what = 'merge-tree';
  // Every record ends with NUL, except git's trailing free-form advice (kept as a note).
  if (tokens[tokens.length - 1]?.length === 0) tokens.pop();
  else if (tokens.length < 2) return err(parseFailure(what, 'output does not end with NUL'));
  const treeText = utf8Lossy.decode(tokens[0] ?? new Uint8Array());
  const tree = parseOid(treeText);
  if (!tree.ok) return err(parseFailure(what, treeText));
  let i = 1;
  const stages: {
    path: RepoRelativePath;
    pathLossy: boolean;
    mode: string;
    oid: Oid;
    stage: number;
  }[] = [];
  for (; i < tokens.length; i++) {
    const t = tokens[i] ?? new Uint8Array();
    if (t.length === 0) {
      i++;
      break;
    }
    const tab = t.indexOf(0x09);
    const head = tab < 0 ? '' : utf8Lossy.decode(t.subarray(0, tab + 1));
    const m = stageLine.exec(head);
    if (m === null) return err(parseFailure(what, utf8Lossy.decode(t)));
    const [, mode = '', oidText = '', stage = '1'] = m;
    const oid = parseOid(oidText);
    const path = decodePath(t.subarray(tab + 1));
    const rel = parseRepoRelativePath(path.text);
    if (!oid.ok || !rel.ok) return err(parseFailure(what, utf8Lossy.decode(t)));
    stages.push({
      path: rel.value,
      pathLossy: path.lossy,
      mode,
      oid: oid.value,
      stage: Number(stage),
    });
  }
  const conflicts = groupStages(stages, what);
  if (!conflicts.ok) return conflicts;
  const messages: MergeMessage[] = [];
  while (i < tokens.length) {
    const countText = utf8Lossy.decode(tokens[i] ?? new Uint8Array());
    if (!/^\d{1,9}$/.test(countText)) {
      // git appends free-form advice (e.g. how to resolve submodule conflicts) without the
      // count/type framing: keep it as one trailing note.
      const note = tokens
        .slice(i)
        .map((t) => utf8Lossy.decode(t))
        .join('\n')
        .trim();
      messages.push({ paths: [], type: 'note', message: note });
      break;
    }
    const count = Number(countText);
    if (i + count + 2 >= tokens.length) return err(parseFailure(what, 'truncated message'));
    const paths: RepoRelativePath[] = [];
    for (let k = 1; k <= count; k++) {
      const p = parseRepoRelativePath(decodePath(tokens[i + k] ?? new Uint8Array()).text);
      if (!p.ok) return err(parseFailure(what, 'message path'));
      paths.push(p.value);
    }
    const type = utf8Lossy.decode(tokens[i + count + 1]);
    const message = utf8Lossy.decode(tokens[i + count + 2]).replace(/\n+$/, '');
    messages.push({ paths, type, message });
    i += count + 3;
  }
  return ok({ tree: tree.value, conflicts: conflicts.value, messages });
}
