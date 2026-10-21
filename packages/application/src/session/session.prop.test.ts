/**
 * Interleaving properties of RepoLock + SessionCaches + RefreshScheduler (testing.md §6):
 * after quiescence the cache equals a fresh read; a preempted worktree read is re-run; no
 * snapshot read holds the lock across its stream; a writer never waits for a snapshot read.
 */
import * as fc from 'fast-check';
import { describe, expect, it } from 'vitest';

import { unsafeRefName } from '@git-averse/domain';
import { ok, type AsyncResult, type Result } from '@git-averse/kernel';
import { interleave } from '@git-averse/testing';

import { makeHarness, untracked, type Harness } from './__fixtures__/harness.js';

type Op =
  | { readonly kind: 'external'; readonly file: string }
  | { readonly kind: 'read' }
  | { readonly kind: 'write'; readonly file: string; readonly force: boolean };

const arbOp: fc.Arbitrary<Op> = fc.oneof(
  fc.record({ kind: fc.constant('external' as const), file: fc.constantFrom('a', 'b', 'c', 'd') }),
  fc.record({ kind: fc.constant('read' as const) }),
  fc.record({
    kind: fc.constant('write' as const),
    file: fc.constantFrom('a', 'b', 'c', 'd'),
    force: fc.boolean(),
  }),
);

/** Toggles an untracked file in the fake repository. */
function toggle(h: Harness, file: string): void {
  h.model.mutate((d) => {
    const has = d.status.entries.some((e) => e.path === file);
    d.status = {
      ...d.status,
      entries: has
        ? d.status.entries.filter((e) => e.path !== file)
        : [...d.status.entries, untracked(file)],
    };
  });
}

async function quiesce(h: Harness): Promise<void> {
  for (let i = 0; i < 5; i++) {
    await h.clock.runAll();
    await h.settle();
  }
}

function freshStatus(h: Harness) {
  return h.model.status.status(h.info, { untracked: h.refresh.untrackedMode });
}

describe('session interleavings', () => {
  it('after quiescence the status cache equals a fresh read; preempted reads are re-run', async () => {
    await fc.assert(
      fc.asyncProperty(
        fc.scheduler(),
        fc.array(arbOp, { minLength: 1, maxLength: 8 }),
        async (s, ops) => {
          const h = await makeHarness();
          const tick = () => s.schedule(Promise.resolve(), 'step');
          /** One entry per loader call (a compare-and-set retry is a second call). */
          const reads: { attempts: number; preempted: number }[] = [];
          const results: Result<unknown>[] = [];
          const tasks = ops.map((op) => async (): Promise<void> => {
            switch (op.kind) {
              case 'external':
                toggle(h, op.file);
                await tick();
                h.refresh.notify([{ area: 'worktree', path: `/repo/${op.file}` }]);
                return;
              case 'read': {
                const result = await h.caches.load('status', () => {
                  const rec = { attempts: 0, preempted: 0 };
                  reads.push(rec);
                  return h.lock.worktreeRead(async (signal): AsyncResult<unknown> => {
                    rec.attempts++;
                    await tick();
                    const r = await h.engine.status.status(
                      h.info,
                      { untracked: 'all' },
                      { signal },
                    );
                    await tick();
                    if (signal.aborted) rec.preempted++;
                    return r;
                  }) as never;
                });
                results.push(result);
                return;
              }
              case 'write':
                await h.lock.write(
                  async () => {
                    await tick();
                    toggle(h, op.file);
                    await tick();
                    if (op.force) await h.refresh.forceRefresh(['index', 'worktree'], 'command');
                    return ok(undefined);
                  },
                  { touches: ['index', 'worktree'] },
                );
                return;
            }
          });
          await interleave(s, tasks);
          await quiesce(h);

          // A preempted read was re-run and returned the re-run's result.
          for (const r of reads) expect(r.attempts).toBe(r.preempted + 1);
          for (const r of results) expect(r.ok).toBe(true);
          // Whatever is cached is current and equals a fresh read.
          const cached = h.caches.status.get();
          if (cached !== undefined) {
            expect(cached.generations).toEqual(h.generations.current());
            expect(ok(cached.value)).toEqual(await freshStatus(h));
          }
          const loaded = await h.caches.load('status', () => freshStatus(h));
          expect(loaded).toEqual(await freshStatus(h));
          expect(h.lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
          h.refresh.stop();
        },
      ),
    );
  });

  it('no snapshot read holds the lock across its stream, and writers never wait for one', async () => {
    type LockOp = 'snapshot' | 'write' | 'worktree';
    await fc.assert(
      fc.asyncProperty(
        fc.scheduler(),
        fc.array(fc.constantFrom<LockOp>('snapshot', 'write', 'worktree'), {
          minLength: 1,
          maxLength: 8,
        }),
        async (s, ops) => {
          const h = await makeHarness({ start: false });
          const tick = () => s.schedule(Promise.resolve(), 'step');
          let resolving = 0;
          let inWorktree = 0;
          let writersWaiting = 0;
          const violations: string[] = [];
          const check = (where: string): void => {
            const st = h.lock.state;
            // Streaming snapshot readers are not counted: only resolving and worktree readers are.
            if (st.readers > resolving + inWorktree)
              violations.push(`${where}: readers ${String(st.readers)}`);
            // A waiting writer is held back only by another writer or by (preempted) worktree reads.
            if (writersWaiting > 0 && !st.writer && inWorktree === 0 && st.readers > resolving) {
              violations.push(`${where}: writer waiting on snapshot`);
            }
          };
          const tasks = ops.map((op) => async (): Promise<void> => {
            switch (op) {
              case 'snapshot': {
                await h.lock.snapshotRead(async () => {
                  resolving++;
                  await tick();
                  check('resolve');
                  resolving--;
                  return ok(['tip']);
                });
                for (let i = 0; i < 3; i++) {
                  await tick();
                  check('stream');
                }
                return;
              }
              case 'worktree':
                await h.lock.worktreeRead(async () => {
                  inWorktree++;
                  await tick();
                  check('worktree');
                  inWorktree--;
                  return ok(undefined);
                });
                return;
              case 'write':
                writersWaiting++;
                await h.lock.write(
                  async () => {
                    writersWaiting--;
                    check('write');
                    await tick();
                    return ok(undefined);
                  },
                  { touches: [] },
                );
                return;
            }
          });
          await interleave(s, tasks);
          expect(violations).toEqual([]);
          expect(h.lock.state).toEqual({ readers: 0, writer: false, queued: 0 });
        },
      ),
    );
  });

  it('echo detection never hides a real change: every mutation is followed by a refresh of its area', async () => {
    const files = [
      {
        path: '/repo/.git/refs/heads/main',
        change: { area: 'refs' as const, ref: unsafeRefName('refs/heads/main') },
      },
      {
        path: '/repo/.git/refs/heads/x',
        change: { area: 'refs' as const, ref: unsafeRefName('refs/heads/x') },
      },
      { path: '/repo/.git/index', change: { area: 'index' as const } },
      { path: '/repo/.git/config', change: { area: 'config' as const } },
      { path: '/repo/.git/MERGE_HEAD', change: { area: 'opState' as const } },
    ];
    type Step =
      | { readonly kind: 'mutate'; readonly file: number }
      | { readonly kind: 'echo'; readonly file: number }
      | { readonly kind: 'wait'; readonly ms: number }
      | { readonly kind: 'write'; readonly file: number; readonly force: boolean };
    const arbStep: fc.Arbitrary<Step> = fc.oneof(
      fc.record({ kind: fc.constant('mutate' as const), file: fc.nat({ max: files.length - 1 }) }),
      fc.record({ kind: fc.constant('echo' as const), file: fc.nat({ max: files.length - 1 }) }),
      fc.record({ kind: fc.constant('wait' as const), ms: fc.integer({ min: 0, max: 400 }) }),
      fc.record({
        kind: fc.constant('write' as const),
        file: fc.nat({ max: files.length - 1 }),
        force: fc.boolean(),
      }),
    );
    await fc.assert(
      fc.asyncProperty(fc.array(arbStep, { maxLength: 25 }), async (steps) => {
        const h = await makeHarness({ refresh: { prefetchStatus: false } });
        let version = 0;
        /** Per area: sequence number of the last unrefreshed mutation. */
        const owed = new Map<string, number>();
        let seq = 0;
        h.session.events.on('repo.changed', (e) => {
          for (const a of e.areas) owed.delete(a);
        });
        const mutate = (i: number): void => {
          const f = files[i];
          if (f === undefined) return;
          h.fs.seed({ [f.path]: `v${String(++version)}\n` });
          owed.set(f.change.area, ++seq);
        };
        for (const step of steps) {
          const f = files[step.kind === 'wait' ? 0 : step.file];
          if (f === undefined) continue;
          switch (step.kind) {
            case 'mutate':
              mutate(step.file);
              h.refresh.notify([{ ...f.change, path: f.path }]);
              break;
            case 'echo':
              h.refresh.notify([{ ...f.change, path: f.path }]);
              break;
            case 'wait':
              await h.clock.advance(step.ms);
              break;
            case 'write':
              await h.lock.write(
                async () => {
                  mutate(step.file);
                  h.refresh.notify([{ ...f.change, path: f.path }]);
                  if (step.force) {
                    await h.refresh.forceRefresh([f.change.area], 'command');
                    await h.refresh.recordFingerprint();
                  }
                  return ok(undefined);
                },
                { touches: [f.change.area] },
              );
              break;
          }
        }
        await quiesce(h);
        expect([...owed.keys()]).toEqual([]);
        h.refresh.stop();
      }),
    );
  });
});
