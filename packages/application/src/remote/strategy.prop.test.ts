import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { selectPullStrategy } from './strategy.js';
import { pullModes } from './types.js';

const bools = ['true', 'false', 'yes', 'no', 'on', 'off', '1', '0', 'TRUE', 'False'];
const rebaseValue = fc.option(fc.constantFrom(...bools, 'merges', 'm', 'interactive', 'i'), {
  nil: null,
});
const ffValue = fc.option(fc.constantFrom(...bools, 'only', 'ONLY'), { nil: null });
const config = fc.record({ branchRebase: rebaseValue, pullRebase: rebaseValue, pullFf: ffValue });

describe('selectPullStrategy properties', () => {
  it('every valid configuration yields a strategy', () => {
    fc.assert(
      fc.property(fc.constantFrom(...pullModes), config, (mode, cfg) => {
        expect(selectPullStrategy(mode, cfg).ok).toBe(true);
      }),
    );
  });

  it('explicit modes decide the kind whatever the configuration', () => {
    fc.assert(
      fc.property(config, (cfg) => {
        const kinds = (['ff-only', 'merge', 'rebase'] as const).map((m) => {
          const r = selectPullStrategy(m, cfg);
          return r.ok ? r.value.kind : 'error';
        });
        expect(kinds).toEqual(['ffOnly', 'merge', 'rebase']);
      }),
    );
  });

  it('branch.<name>.rebase, when set, overrides pull.rebase in auto mode', () => {
    fc.assert(
      fc.property(rebaseValue, rebaseValue, ffValue, (branch, pull, ff) => {
        fc.pre(branch !== null);
        const a = selectPullStrategy('auto', {
          branchRebase: branch,
          pullRebase: pull,
          pullFf: ff,
        });
        const b = selectPullStrategy('auto', {
          branchRebase: branch,
          pullRebase: null,
          pullFf: ff,
        });
        expect(a.ok && b.ok && a.value.kind === b.value.kind).toBe(true);
      }),
    );
  });

  it('only rebase strategies may use --rebase-merges; only ffOnly uses ff "only"', () => {
    fc.assert(
      fc.property(fc.constantFrom(...pullModes), config, (mode, cfg) => {
        const r = selectPullStrategy(mode, cfg);
        if (!r.ok) return;
        if (r.value.rebaseMerges) expect(r.value.kind).toBe('rebase');
        expect(r.value.ff === 'only').toBe(r.value.kind === 'ffOnly');
      }),
    );
  });
});
