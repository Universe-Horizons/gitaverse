import { describe, expect, it } from 'vitest';

import { parseGitBool, selectPullStrategy, type PullConfig } from './strategy.js';
import type { PullMode } from './types.js';

const none: PullConfig = { branchRebase: null, pullRebase: null, pullFf: null };

function pick(mode: PullMode, cfg: Partial<PullConfig> = {}) {
  const r = selectPullStrategy(mode, { ...none, ...cfg });
  if (!r.ok) throw new Error(`unexpected ${r.error.code}`);
  return r.value;
}

describe('parseGitBool', () => {
  it.each([
    ['true', true],
    ['TRUE', true],
    ['yes', true],
    ['On', true],
    ['1', true],
    ['', true],
    [' true ', true],
    ['false', false],
    ['No', false],
    ['off', false],
    ['0', false],
  ])('%j → %s', (v, want) => {
    expect(parseGitBool(v)).toBe(want);
  });

  it.each(['2', 'maybe', 'tru', 'only', 'merges'])('%j is not a boolean', (v) => {
    expect(parseGitBool(v)).toBeUndefined();
  });
});

describe('selectPullStrategy: strategy selection matrix', () => {
  // [mode, branch.rebase, pull.rebase, pull.ff] → [kind, ff, rebaseMerges, source]
  const matrix: [
    PullMode,
    string | null,
    string | null,
    string | null,
    string,
    string,
    boolean,
    string,
  ][] = [
    ['auto', null, null, null, 'merge', 'auto', false, 'default'],
    ['auto', null, 'true', null, 'rebase', 'auto', false, 'pull.rebase'],
    ['auto', null, 'false', null, 'merge', 'auto', false, 'pull.rebase'],
    ['auto', null, 'merges', null, 'rebase', 'auto', true, 'pull.rebase'],
    ['auto', null, 'm', null, 'rebase', 'auto', true, 'pull.rebase'],
    ['auto', null, 'interactive', null, 'rebase', 'auto', false, 'pull.rebase'],
    ['auto', null, 'i', null, 'rebase', 'auto', false, 'pull.rebase'],
    ['auto', null, null, 'only', 'ffOnly', 'only', false, 'pull.ff'],
    ['auto', null, null, 'false', 'merge', 'no', false, 'pull.ff'],
    ['auto', null, null, 'true', 'merge', 'auto', false, 'pull.ff'],
    ['auto', null, 'true', 'only', 'rebase', 'auto', false, 'pull.rebase'],
    ['auto', null, 'false', 'only', 'ffOnly', 'only', false, 'pull.ff'],
    ['auto', 'true', 'false', null, 'rebase', 'auto', false, 'branch.rebase'],
    ['auto', 'false', 'true', null, 'merge', 'auto', false, 'branch.rebase'],
    ['auto', 'merges', null, 'false', 'rebase', 'auto', true, 'branch.rebase'],
    ['auto', 'false', null, 'false', 'merge', 'no', false, 'pull.ff'],
    ['ff-only', null, 'true', 'false', 'ffOnly', 'only', false, 'mode'],
    ['merge', null, 'true', null, 'merge', 'auto', false, 'mode'],
    ['merge', null, null, 'false', 'merge', 'no', false, 'mode'],
    ['merge', null, null, 'only', 'merge', 'auto', false, 'mode'],
    ['rebase', null, null, 'only', 'rebase', 'auto', false, 'mode'],
    ['rebase', 'merges', null, null, 'rebase', 'auto', true, 'mode'],
    ['rebase', null, 'false', null, 'rebase', 'auto', false, 'mode'],
  ];
  it.each(matrix)(
    'mode %s, branch.rebase %j, pull.rebase %j, pull.ff %j → %s (ff %s, merges %s, from %s)',
    (mode, branchRebase, pullRebase, pullFf, kind, ff, merges, source) => {
      const s = pick(mode, { branchRebase, pullRebase, pullFf });
      expect(s).toEqual({ kind, ff, rebaseMerges: merges, source });
    },
  );

  it.each([
    ['pull.ff', { pullFf: 'sometimes' }],
    ['pull.rebase', { pullRebase: 'preserve' }],
    ['branch.<name>.rebase', { branchRebase: 'yes please' }],
  ])('rejects an invalid %s value with InvalidArgument', (key, cfg) => {
    const r = selectPullStrategy('auto', { ...none, ...cfg });
    expect(r.ok).toBe(false);
    if (!r.ok) {
      expect(r.error.code).toBe('InvalidArgument');
      expect(r.error.details['key']).toBe(key);
    }
  });

  it('validates the configuration even for explicit modes (git refuses invalid values too)', () => {
    expect(selectPullStrategy('ff-only', { ...none, pullFf: 'bogus' }).ok).toBe(false);
  });

  it('accepts git boolean spellings in any case', () => {
    expect(pick('auto', { pullRebase: 'YES' }).kind).toBe('rebase');
    expect(pick('auto', { pullFf: 'ONLY' }).kind).toBe('ffOnly');
    expect(pick('auto', { pullFf: 'Off' }).ff).toBe('no');
  });
});
