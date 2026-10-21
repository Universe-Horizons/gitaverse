import { describe, expect, it } from 'vitest';

import {
  isValidPrune,
  maintenanceParamsSchema,
  normalizeTasks,
  overallStatus,
  parseParams,
  resolveOptions,
} from './tasks.js';
import type { MaintenanceTask, TaskResult } from './types.js';

const r = (status: TaskResult['status']): TaskResult => ({ task: 'gc', status, durationMs: 0 });

describe('normalizeTasks', () => {
  it('orders canonically and removes duplicates', () => {
    const v = normalizeTasks(['lfs-prune', 'commit-graph', 'gc', 'gc', 'maintenance']);
    expect(v).toEqual({ ok: true, value: ['maintenance', 'gc', 'commit-graph', 'lfs-prune'] });
  });
  it('keeps a single task', () => {
    expect(normalizeTasks(['commit-graph'])).toEqual({ ok: true, value: ['commit-graph'] });
  });
  it('rejects an empty selection', () => {
    const v = normalizeTasks([]);
    expect(!v.ok && v.error.code).toBe('InvalidArgument');
  });
  it('rejects unknown tasks (also hostile strings)', () => {
    for (const bad of ['fsck', '--all', 'gc;rm -rf /', '']) {
      const v = normalizeTasks(['gc', bad as MaintenanceTask]);
      expect(!v.ok && v.error.code).toBe('InvalidArgument');
    }
  });
});

describe('isValidPrune', () => {
  it.each(['now', 'never', '2.weeks.ago', '1.day.ago', '30.minutes.ago', '999999.years.ago'])(
    'accepts %s',
    (s) => {
      expect(isValidPrune(s)).toBe(true);
    },
  );
  it.each([
    '',
    '--all',
    '-1',
    'now ',
    ' now',
    'NOW',
    '2.weeks',
    'weeks.ago',
    '2.fortnights.ago',
    '1234567.days.ago',
    '2.weeks.ago\n--aggressive',
    '1.day.ago;x',
    '１.day.ago',
  ])('rejects %j', (s) => {
    expect(isValidPrune(s)).toBe(false);
  });
});

describe('parameters', () => {
  it('accepts full options', () => {
    const v = parseParams({
      tasks: ['gc'],
      gc: { prune: 'now', auto: true },
      commitGraph: { changedPaths: false },
    });
    expect(v.ok).toBe(true);
  });
  it.each([
    {},
    { tasks: [] },
    { tasks: ['nope'] },
    { tasks: ['gc'], extra: 1 },
    { tasks: ['gc'], gc: { prune: '--x' } },
    { tasks: ['gc'], gc: { unknown: true } },
    { tasks: ['gc'], commitGraph: { changedPaths: 'yes' } },
    { tasks: 'gc' },
    null,
    'gc',
  ])('rejects %j', (p) => {
    const v = parseParams(p);
    expect(!v.ok && v.error.code).toBe('InvalidArgument');
  });
  it('limits the task list length', () => {
    expect(maintenanceParamsSchema.safeParse({ tasks: Array(100).fill('gc') }).success).toBe(false);
  });
  it('resolves defaults', () => {
    expect(resolveOptions({})).toEqual({ prune: undefined, auto: false, changedPaths: true });
    expect(
      resolveOptions({ gc: { prune: 'now', auto: true }, commitGraph: { changedPaths: false } }),
    ).toEqual({ prune: 'now', auto: true, changedPaths: false });
  });
});

describe('overallStatus', () => {
  it('maps result mixes', () => {
    expect(overallStatus([r('done'), r('done')], false)).toBe('ok');
    expect(overallStatus([r('done'), r('skipped')], false)).toBe('ok');
    expect(overallStatus([r('done'), r('failed')], false)).toBe('partial');
    expect(overallStatus([r('failed'), r('skipped')], false)).toBe('failed');
    expect(overallStatus([r('skipped')], false)).toBe('nothingToDo');
    expect(overallStatus([], false)).toBe('nothingToDo');
    expect(overallStatus([r('done'), r('failed')], true)).toBe('cancelled');
  });
});
