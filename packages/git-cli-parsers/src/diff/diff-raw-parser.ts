import type { DiffStatus, FileDiffSummary, RepoRelativePath } from '@git-averse/domain';
import { err, ok, type Result } from '@git-averse/kernel';

import { NUL, TAB, splitBytes } from '../internal/bytes.js';
import { parseError } from '../internal/errors.js';
import { decodeUtf8 } from '../internal/utf8.js';
import { relPathValue } from '../internal/values.js';

const PARSER = 'diff raw';
const rawHeader =
  /^:([0-7]{6}) ([0-7]{6}) ([0-9a-f]{4,64}) ([0-9a-f]{4,64}) ([ACDMRTUX])(\d{0,3})$/;
const numstatPattern = /^(-|\d+)\t(-|\d+)\t$/;
const SUBMODULE_MODE = '160000';
const NO_MODE = '000000';

interface RawEntry {
  readonly status: DiffStatus;
  readonly score?: number;
  readonly modeOld: string;
  readonly modeNew: string;
  readonly origPath?: RepoRelativePath;
  readonly path: RepoRelativePath;
}

interface NumstatEntry {
  readonly path: RepoRelativePath;
  readonly additions?: number;
  readonly deletions?: number;
  readonly binary: boolean;
}

type Fail = Result<never>;
const bad = (reason: string, record: number, near?: Uint8Array | string): Fail =>
  err(parseError(PARSER, reason, near === undefined ? { record } : { record, near }));

function path(token: Uint8Array | undefined, record: number): Result<RepoRelativePath> {
  if (token === undefined) return bad('missing path', record);
  return relPathValue(PARSER, decodeUtf8(token), record);
}

function toSummary(raw: RawEntry, num: NumstatEntry | undefined): FileDiffSummary {
  const submodule = raw.modeOld === SUBMODULE_MODE || raw.modeNew === SUBMODULE_MODE;
  return {
    path: raw.path,
    ...(raw.origPath === undefined ? {} : { origPath: raw.origPath }),
    status: raw.status,
    ...((raw.status === 'R' || raw.status === 'C') && raw.score !== undefined
      ? { similarity: raw.score }
      : {}),
    ...(num?.additions === undefined ? {} : { additions: num.additions }),
    ...(num?.deletions === undefined ? {} : { deletions: num.deletions }),
    binary: num?.binary ?? false,
    ...(raw.modeOld === NO_MODE ? {} : { modeOld: raw.modeOld }),
    ...(raw.modeNew === NO_MODE ? {} : { modeNew: raw.modeNew }),
    ...(submodule ? { submodule: true } : {}),
  };
}

/**
 * Parses the combined output of `git diff --raw -z --numstat` (any diff form: `diff A B`,
 * `diff --cached`, `diff-tree -r A B`): the raw section (`:mOld mNew oOld oNew S[score]` then
 * one path, or two for renames/copies) followed by the numstat section (`added TAB deleted TAB
 * path`, or `TAB` then old and new path for renames). git flushes the same file-pair queue
 * once per format, so numstat entries correspond to raw entries one to one and in order; they
 * are paired by position (a path may occur twice, e.g. `U` and `M` during a conflict) and the
 * paths must agree. `-` counts mean binary. Output without a numstat section is accepted.
 *
 * Merge `--cc`/`-c` output (`::` headers) is not supported.
 *
 * @returns the files in git's order, or Err with ParseError for malformed entries, combined
 *   diff headers, a numstat count that differs from the raw count, or a numstat path that does
 *   not match its raw entry.
 */
export class DiffRawParser {
  parseAll(bytes: Uint8Array): Result<readonly FileDiffSummary[]> {
    const tokens = splitBytes(bytes, NUL);
    const raws: RawEntry[] = [];
    let i = 0;
    for (; i < tokens.length; i++) {
      const token = tokens[i] ?? new Uint8Array(0);
      if (token[0] !== 0x3a) break; // ':'
      const text = decodeUtf8(token);
      if (text.startsWith('::')) return bad('combined diff output is not supported', i, text);
      const m = rawHeader.exec(text);
      if (m === null) return bad('malformed raw entry', i, text);
      const [, modeOld = '', modeNew = '', , , letter = '', score = ''] = m;
      // The pattern admits only DiffStatus letters.
      const status = letter as DiffStatus;
      const first = path(tokens[++i], i);
      if (!first.ok) return first;
      let entry: RawEntry = { status, modeOld, modeNew, path: first.value };
      if (score !== '') entry = { ...entry, score: Number(score) };
      if (status === 'R' || status === 'C') {
        const second = path(tokens[++i], i);
        if (!second.ok) return second;
        entry = { ...entry, origPath: first.value, path: second.value };
      }
      raws.push(entry);
    }
    const nums: NumstatEntry[] = [];
    for (; i < tokens.length; i++) {
      const token = tokens[i] ?? new Uint8Array(0);
      const secondTab = token.indexOf(TAB, token.indexOf(TAB) + 1);
      const m =
        secondTab < 0 ? null : numstatPattern.exec(decodeUtf8(token.subarray(0, secondTab + 1)));
      if (m === null) return bad('malformed numstat entry', i, token);
      const [, added = '', deleted = ''] = m;
      let p: Result<RepoRelativePath>;
      if (secondTab === token.length - 1) {
        // Rename/copy: old and new paths follow as separate tokens.
        i += 2;
        p = path(tokens[i], i);
      } else {
        p = path(token.subarray(secondTab + 1), i);
      }
      if (!p.ok) return p;
      const binary = added === '-' || deleted === '-';
      nums.push({
        path: p.value,
        binary,
        ...(binary ? {} : { additions: Number(added), deletions: Number(deleted) }),
      });
    }
    if (nums.length > 0 && nums.length !== raws.length) {
      return bad(
        `numstat count ${String(nums.length)} differs from raw count ${String(raws.length)}`,
        i,
      );
    }
    const out: FileDiffSummary[] = [];
    for (let k = 0; k < raws.length; k++) {
      const raw = raws[k];
      if (raw === undefined) break;
      const num = nums[k];
      if (num !== undefined && num.path !== raw.path) {
        return bad('numstat path does not match its raw entry', k, num.path);
      }
      out.push(toSummary(raw, num));
    }
    return ok(out);
  }
}
