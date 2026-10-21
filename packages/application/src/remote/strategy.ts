/**
 * Pull strategy selection (Strategy pattern, F-075): which of fast-forward-only, merge and rebase
 * a pull uses, from the requested mode and git's configuration (`branch.<name>.rebase`,
 * `pull.rebase`, `pull.ff`). Pure.
 */
import { ok, type Result } from '@git-averse/kernel';

import { remoteFail } from './internal/support.js';
import type { PullMode, PullStrategyKind } from './types.js';

/** The configuration values a pull consults (`null` when unset). */
export interface PullConfig {
  /** `branch.<name>.rebase` of the branch being pulled. */
  readonly branchRebase: string | null;
  readonly pullRebase: string | null;
  readonly pullFf: string | null;
}

/** Where the decision came from. */
export type PullStrategySource = 'mode' | 'branch.rebase' | 'pull.rebase' | 'pull.ff' | 'default';

/** The strategy a pull uses. */
export interface PullStrategy {
  readonly kind: PullStrategyKind;
  /** For merges: `auto` fast-forwards when possible, `no` always creates a merge commit. */
  readonly ff: 'auto' | 'only' | 'no';
  /** `--rebase-merges` (`pull.rebase = merges`). */
  readonly rebaseMerges: boolean;
  readonly source: PullStrategySource;
}

/**
 * git's boolean spelling (`git config --type=bool`): `true`/`yes`/`on`/`1` and
 * `false`/`no`/`off`/`0`, case-insensitive; an empty value is a key written without `= value`,
 * which git reads as true. `undefined` for anything else.
 */
export function parseGitBool(value: string): boolean | undefined {
  const v = value.trim().toLowerCase();
  if (v === '' || v === 'true' || v === 'yes' || v === 'on' || v === '1') return true;
  if (v === 'false' || v === 'no' || v === 'off' || v === '0') return false;
  return undefined;
}

type RebaseValue = 'false' | 'true' | 'merges';

/** `pull.rebase` / `branch.<name>.rebase`: a boolean, `merges`/`m` or `interactive`/`i`. */
function parseRebase(value: string): RebaseValue | undefined {
  const v = value.trim().toLowerCase();
  if (v === 'merges' || v === 'm') return 'merges';
  // Interactive pulls need an editor; the core runs them as plain rebases.
  if (v === 'interactive' || v === 'i') return 'true';
  const b = parseGitBool(v);
  if (b === undefined) return undefined;
  return b ? 'true' : 'false';
}

/** `pull.ff`: a boolean or `only`. */
function parseFf(value: string): 'auto' | 'only' | 'no' | undefined {
  const v = value.trim().toLowerCase();
  if (v === 'only') return 'only';
  const b = parseGitBool(v);
  if (b === undefined) return undefined;
  return b ? 'auto' : 'no';
}

function invalid(key: string, value: string): Result<never> {
  return remoteFail(
    'InvalidArgument',
    'pull.invalidConfig',
    'The git configuration has an invalid value for {key}.',
    { key, value },
  );
}

/**
 * Selects the strategy.
 *
 * - An explicit mode wins: `ff-only`; `merge` (a merge commit is forced only when `pull.ff` is
 *   false); `rebase` (with `--rebase-merges` when the rebase setting says `merges`).
 * - `auto`: `branch.<name>.rebase`, else `pull.rebase`, when true → rebase; otherwise
 *   `pull.ff = only` → fast-forward only; otherwise merge (`pull.ff = false` → always a merge
 *   commit, else fast-forward when possible). An explicit rebase setting wins over
 *   `pull.ff = only`.
 *
 * @returns Err with `InvalidArgument` (`details.key`) when a consulted value is not one git
 * accepts.
 */
export function selectPullStrategy(mode: PullMode, cfg: PullConfig): Result<PullStrategy> {
  let ff: 'auto' | 'only' | 'no' | undefined;
  if (cfg.pullFf !== null) {
    ff = parseFf(cfg.pullFf);
    if (ff === undefined) return invalid('pull.ff', cfg.pullFf);
  }
  let rebase: RebaseValue | undefined;
  let rebaseSource: PullStrategySource = 'default';
  if (cfg.branchRebase !== null) {
    rebase = parseRebase(cfg.branchRebase);
    if (rebase === undefined) return invalid('branch.<name>.rebase', cfg.branchRebase);
    rebaseSource = 'branch.rebase';
  } else if (cfg.pullRebase !== null) {
    rebase = parseRebase(cfg.pullRebase);
    if (rebase === undefined) return invalid('pull.rebase', cfg.pullRebase);
    rebaseSource = 'pull.rebase';
  }
  const rebaseMerges = rebase === 'merges';
  switch (mode) {
    case 'ff-only':
      return ok({ kind: 'ffOnly', ff: 'only', rebaseMerges: false, source: 'mode' });
    case 'merge':
      return ok({
        kind: 'merge',
        ff: ff === 'no' ? 'no' : 'auto',
        rebaseMerges: false,
        source: 'mode',
      });
    case 'rebase':
      return ok({ kind: 'rebase', ff: 'auto', rebaseMerges, source: 'mode' });
    case 'auto':
      if (rebase !== undefined && rebase !== 'false') {
        return ok({ kind: 'rebase', ff: 'auto', rebaseMerges, source: rebaseSource });
      }
      if (ff === 'only') {
        return ok({ kind: 'ffOnly', ff: 'only', rebaseMerges: false, source: 'pull.ff' });
      }
      return ok({
        kind: 'merge',
        ff: ff ?? 'auto',
        rebaseMerges: false,
        source: ff === undefined ? (rebase === undefined ? 'default' : rebaseSource) : 'pull.ff',
      });
  }
}
