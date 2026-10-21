/**
 * Golden tests of the todo syntax: todos written by git 2.43 (`rebase -i`, with and without
 * `--rebase-merges`, abbreviated ids, comment block) parse into the expected plans, and a plan
 * with every kind of item renders exactly the recorded text.
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import { expectOk } from './__fixtures__/checks.js';
import { RebasePlan } from './plan.js';
import type { PlanEntry } from './types.js';

const dir = join(dirname(fileURLToPath(import.meta.url)), '__golden__', 'git-2.43.0');
const read = (name: string) => readFileSync(join(dir, name), 'utf8');
// Golden data written by hand from a recorded git 2.43.0 repository.
const commits = JSON.parse(read('commits.json')) as Record<string, string>;
const all = Object.values(commits);
const expand = (prefix: string) => all.find((o) => o.startsWith(prefix));

describe('todo golden files (git 2.43.0)', () => {
  it('parses the --rebase-merges todo git writes', () => {
    const plan = expectOk(RebasePlan.fromTodo(read('rebase-merges.todo'), { expand }));
    const expected = JSON.parse(read('rebase-merges.expected.json')) as PlanEntry[];
    expect(plan.entries).toEqual(expected);
    expect(plan.validate().ok).toBe(true);
  });

  it('parses the plain todo git writes into the plan of the same range', () => {
    const plan = expectOk(RebasePlan.fromTodo(read('plain.todo'), { expand }));
    const expected = RebasePlan.fromCommits([
      { oid: commits['addB'] ?? '', subject: 'Add b' },
      { oid: commits['addC'] ?? '', subject: 'Add c # hash' },
      { oid: commits['addD'] ?? '', subject: 'Add d ✓' },
    ]);
    expect(plan.equals(expected)).toBe(true);
  });

  it('renders every kind of item exactly as recorded, and reads it back', () => {
    const merges = expectOk(RebasePlan.fromTodo(read('rebase-merges.todo'), { expand }));
    let p = expectOk(merges.reword(2, 'Add b, reworded ✓\n\nWith a "quoted" body.\n'));
    p = expectOk(p.move(8, 5));
    p = expectOk(p.fixup(5, { keepMessage: true }));
    const merge = p.entries.findIndex((e) => e.action === 'merge');
    p = expectOk(p.remove(merge));
    p = expectOk(
      p.insert(merge, {
        action: 'merge',
        heads: ['side'],
        original: commits['merge'] ?? '',
        message: 'Merge side\n',
      }),
    );
    p = expectOk(p.insert(p.entries.length, { action: 'exec', command: 'make test' }));
    p = expectOk(p.insert(p.entries.length, { action: 'break' }));
    p = expectOk(p.insert(p.entries.length, { action: 'update-ref', ref: 'refs/heads/topic' }));
    expect(p.toTodo()).toBe(read('rendered.todo'));
    expect(expectOk(RebasePlan.fromTodo(read('rendered.todo'))).equals(p)).toBe(true);
  });
});
