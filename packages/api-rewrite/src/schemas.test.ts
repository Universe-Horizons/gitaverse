/** Wire schema validation: shapes, limits, injection-prone syntax, strictness, unicode. */
import { describe, expect, it } from 'vitest';

import { hasControl, planEntrySchema, rewriteSchemas, repoIdParam } from './schemas.js';

const m = rewriteSchemas.methods;
const repoId = 'r-1';
const oid = 'a'.repeat(40);
const valid = (schema: { safeParse: (v: unknown) => { success: boolean } }, v: unknown) =>
  schema.safeParse(v).success;

describe('hasControl', () => {
  it.each([
    ['', false],
    ['plain', false],
    ['ünïcödé 日本語 🎉', false],
    ['a\tb', true],
    ['a\nb', true],
    ['a\0b', true],
    ['a\x7fb', true],
    ['a b', false],
  ])('%j -> %s', (s, expected) => {
    expect(hasControl(s)).toBe(expected);
  });
});

describe('repository id', () => {
  it.each(['', 'x'.repeat(4097)])('refuses %j-ish', (s) => {
    expect(repoIdParam.safeParse(s).success).toBe(false);
  });

  it('every repo method refuses a missing or foreign-typed id and unknown members', () => {
    for (const [name, spec] of Object.entries(m)) {
      if (name === 'rebase.todo' || name === 'rebase.parseTodo') continue;
      expect(valid(spec.params, {}), name).toBe(false);
      expect(valid(spec.params, { repoId: 5 }), name).toBe(false);
      expect(valid(spec.params, { repoId, surprise: 1 }), name).toBe(false);
    }
  });
});

describe('revisions and commit ids', () => {
  const merge = (p: Record<string, unknown>) =>
    valid(m['merge.run'].params, { repoId, source: 'topic', ...p });

  it('accepts branch names, refs, expressions and unicode', () => {
    for (const source of ['topic', 'refs/heads/feat/x', 'HEAD~3', 'v1.0^{commit}', 'ünï-日本', oid])
      expect(merge({ source }), source).toBe(true);
    expect(merge({ source: 'a'.repeat(1024) })).toBe(true);
  });

  it.each(['', '-', '--upload-pack=x', '-b', 'a\nb', 'a\0b', 'a\tb', '\x7f', 'a'.repeat(1025)])(
    'refuses the revision %j',
    (source) => {
      expect(merge({ source })).toBe(false);
    },
  );

  it('ff is one of auto, only, no', () => {
    for (const ff of ['auto', 'only', 'no']) expect(merge({ ff })).toBe(true);
    for (const ff of ['yes', '', 1, null]) expect(merge({ ff })).toBe(false);
  });

  it('commit ids are 4 to 64 hex digits', () => {
    const reword = (o: unknown) =>
      valid(m['rebase.reword'].params, { repoId, oid: o, message: 'm' });
    expect(reword('abcd')).toBe(true);
    expect(reword('ABCDEF0123')).toBe(true);
    expect(reword('f'.repeat(64))).toBe(true);
    for (const bad of ['abc', 'f'.repeat(65), 'xyz1', '-abcd', 'abcd\n', ''])
      expect(reword(bad), bad).toBe(false);
  });

  it('messages refuse NUL and are bounded', () => {
    const reword = (message: string) => valid(m['rebase.reword'].params, { repoId, oid, message });
    expect(reword('multi\nline\r\nmessage ✓')).toBe(true);
    expect(reword('')).toBe(true);
    expect(reword('a\0b')).toBe(false);
    expect(reword('x'.repeat(1_000_001))).toBe(false);
  });
});

describe('plan entries', () => {
  const ok = (e: unknown) => valid(planEntrySchema, e);

  it('accepts every entry kind', () => {
    for (const action of ['pick', 'reword', 'edit', 'squash', 'fixup', 'drop'])
      expect(ok({ action, oid }), action).toBe(true);
    expect(ok({ action: 'fixup', oid, fixupMessage: 'use', subject: 's', message: 'm' })).toBe(
      true,
    );
    expect(ok({ action: 'exec', command: 'npm test' })).toBe(true);
    expect(ok({ action: 'break' })).toBe(true);
    expect(ok({ action: 'label', label: 'onto' })).toBe(true);
    expect(ok({ action: 'reset', label: 'onto' })).toBe(true);
    expect(ok({ action: 'merge', heads: ['a'], original: oid, message: 'm' })).toBe(true);
    expect(ok({ action: 'update-ref', ref: 'refs/heads/x' })).toBe(true);
  });

  it('refuses unknown actions, missing or malformed members and extras', () => {
    expect(ok({ action: 'yolo', oid })).toBe(false);
    expect(ok({ action: 'pick' })).toBe(false);
    expect(ok({ action: 'pick', oid: 'nothex!' })).toBe(false);
    expect(ok({ action: 'pick', oid, extra: 1 })).toBe(false);
    expect(ok({ action: 'exec', command: '' })).toBe(false);
    expect(ok({ action: 'exec', command: 'a\nb' })).toBe(false);
    expect(ok({ action: 'exec', command: 'x'.repeat(8193) })).toBe(false);
    expect(ok({ action: 'merge', heads: [] })).toBe(false);
    expect(ok({ action: 'fixup', oid, fixupMessage: 'keep' })).toBe(false);
    expect(ok({ action: 'update-ref', ref: '-x' })).toBe(false);
    expect(ok({ action: 'label', label: 'a\nb' })).toBe(false);
  });

  it('rebase.run and cherryPick.runPlan refuse an empty plan; rebase.todo accepts one to be reported', () => {
    expect(valid(m['rebase.run'].params, { repoId, plan: [] })).toBe(false);
    expect(valid(m['cherryPick.runPlan'].params, { repoId, plan: [] })).toBe(false);
    expect(valid(m['rebase.todo'].params, { entries: [] })).toBe(true);
  });

  it('refuses a plan above 20000 entries', () => {
    const entries = Array.from({ length: 20_001 }, () => ({ action: 'break' }));
    expect(valid(m['rebase.run'].params, { repoId, plan: entries })).toBe(false);
    expect(valid(m['rebase.run'].params, { repoId, plan: entries.slice(1) })).toBe(true);
  });
});

describe('ranges and options', () => {
  it('rebase ranges are strict and their revisions are checked', () => {
    const plan = (range: unknown) => valid(m['rebase.plan'].params, { repoId, range });
    expect(plan({ upstream: 'main' })).toBe(true);
    expect(plan({ onto: 'main', from: oid, to: 'topic' })).toBe(true);
    expect(plan({ root: true })).toBe(true);
    expect(plan({})).toBe(true);
    expect(plan({ upstream: '--onto=x' })).toBe(false);
    expect(plan({ upstream: 'a\0' })).toBe(false);
    expect(plan({ other: 1 })).toBe(false);
    expect(plan(undefined)).toBe(false);
  });

  it('rebase.plan limit is 1 to 10000', () => {
    const plan = (limit: number) =>
      valid(m['rebase.plan'].params, { repoId, range: { upstream: 'm' }, limit });
    expect(plan(1)).toBe(true);
    expect(plan(10_000)).toBe(true);
    expect(plan(0)).toBe(false);
    expect(plan(10_001)).toBe(false);
    expect(plan(1.5)).toBe(false);
  });

  it('rebaseMerges is a boolean or rebase-cousins', () => {
    const run = (rebaseMerges: unknown) =>
      valid(m['rebase.run'].params, { repoId, range: { upstream: 'm' }, rebaseMerges });
    expect(run(true)).toBe(true);
    expect(run(false)).toBe(true);
    expect(run('rebase-cousins')).toBe(true);
    expect(run('yes')).toBe(false);
  });

  it('cherry-pick mainline is 1 to 64 and oids are bounded', () => {
    const pick = (p: Record<string, unknown>) =>
      valid(m['cherryPick.run'].params, { repoId, oids: [oid], ...p });
    expect(pick({ mainline: 1 })).toBe(true);
    expect(pick({ mainline: 0 })).toBe(false);
    expect(pick({ mainline: 65 })).toBe(false);
    expect(pick({ oids: [] })).toBe(false);
    expect(pick({ oids: Array.from({ length: 1001 }, () => oid) })).toBe(false);
    expect(pick({ oids: ['-x'] })).toBe(false);
  });
});

describe('conflict methods', () => {
  it('paths: bounded lists of control-free strings', () => {
    const mark = (paths: unknown) => valid(m['conflicts.markResolved'].params, { repoId, paths });
    expect(mark(['a.txt', 'dir/ü ñ.txt'])).toBe(true);
    expect(mark([])).toBe(false);
    expect(mark([''])).toBe(false);
    expect(mark(['a\nb'])).toBe(false);
    expect(mark(['a\0b'])).toBe(false);
    expect(mark(Array.from({ length: 10_001 }, (_, i) => `f${i}`))).toBe(false);
  });

  it('takeSide needs ours or theirs', () => {
    const take = (side: unknown) =>
      valid(m['conflicts.takeSide'].params, { repoId, paths: ['a'], side });
    expect(take('ours')).toBe(true);
    expect(take('theirs')).toBe(true);
    expect(take('both')).toBe(false);
  });

  it('resolutions are a closed union and the text refuses NUL', () => {
    const res = (resolution: unknown) =>
      valid(m['conflicts.resolve'].params, { repoId, path: 'a', resolution });
    expect(res({ kind: 'ours' })).toBe(true);
    expect(res({ kind: 'theirs' })).toBe(true);
    expect(res({ kind: 'delete' })).toBe(true);
    expect(res({ kind: 'text', text: 'a\r\nb\n' })).toBe(true);
    expect(res({ kind: 'text', text: '' })).toBe(true);
    expect(res({ kind: 'text', text: 'a\0b' })).toBe(false);
    expect(res({ kind: 'text' })).toBe(false);
    expect(res({ kind: 'file', file: {} })).toBe(false);
    expect(res({ kind: 'ours', text: 'x' })).toBe(false);
  });

  it('merge tools: a program name or absolute path, never an option or a relative path', () => {
    const tool = (executable: string, args: string[] = []) =>
      valid(m['conflicts.launchTool'].params, { repoId, path: 'a', tool: { executable, args } });
    expect(tool('meld')).toBe(true);
    expect(tool('/usr/bin/meld', ['--auto-merge', '$LOCAL'])).toBe(true);
    expect(tool('C:\\Program Files\\Meld\\Meld.exe')).toBe(true);
    expect(tool('C:/tools/meld.exe')).toBe(true);
    expect(tool('\\\\server\\share\\m.exe')).toBe(true);
    for (const bad of [
      '',
      '-x',
      '--help',
      './meld',
      '../meld',
      'bin/meld',
      'a\nb',
      'a\0b',
      'x'.repeat(4097),
    ])
      expect(tool(bad), bad).toBe(false);
    expect(tool('meld', ['a\0b'])).toBe(false);
    expect(
      tool(
        'meld',
        Array.from({ length: 65 }, () => 'x'),
      ),
    ).toBe(false);
    expect(
      valid(m['conflicts.launchTool'].params, {
        repoId,
        path: 'a',
        tool: { executable: 'meld', args: [], shell: true },
      }),
    ).toBe(false);
  });

  it('stages maxBytes is bounded', () => {
    const st = (maxBytes: number) =>
      valid(m['conflicts.stages'].params, { repoId, path: 'a', maxBytes });
    expect(st(0)).toBe(true);
    expect(st(64 * 1024 * 1024)).toBe(true);
    expect(st(-1)).toBe(false);
    expect(st(64 * 1024 * 1024 + 1)).toBe(false);
  });
});

describe('sequencer and todo methods', () => {
  it('expect names an operation kind', () => {
    for (const expect_ of ['merge', 'rebase', 'cherryPick', 'revert', 'bisect'])
      expect(valid(m['operation.continue'].params, { repoId, expect: expect_ })).toBe(true);
    expect(valid(m['operation.continue'].params, { repoId, expect: 'pull' })).toBe(false);
    expect(valid(m['operation.abort'].params, { repoId })).toBe(true);
  });

  it('parseTodo refuses NUL and oversized text', () => {
    expect(valid(m['rebase.parseTodo'].params, { text: 'pick abc\r\n' })).toBe(true);
    expect(valid(m['rebase.parseTodo'].params, { text: 'a\0' })).toBe(false);
    expect(valid(m['rebase.parseTodo'].params, { text: 'x'.repeat(10_000_001) })).toBe(false);
  });
});

describe('event and result schemas', () => {
  it('operation.changed carries the repository and a banner', () => {
    const e = rewriteSchemas.events['operation.changed'];
    const banner = {
      operation: { kind: 'none' },
      kind: 'none',
      conflicts: [],
      sides: { ours: 'main', theirs: '' },
      actions: { continue: false, skip: false, abort: false },
    };
    expect(valid(e, { repoId, banner })).toBe(true);
    expect(valid(e, { banner })).toBe(false);
    expect(valid(e, { repoId, banner: { ...banner, kind: 'nope' } })).toBe(false);
  });
});
