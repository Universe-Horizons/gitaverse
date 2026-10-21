/** `bridgeEvents`: scoping by operation, ordering, dropped strays, release. */
import { describe, expect, it } from 'vitest';

import type { OpEvents } from '@git-averse/application';
import { AppError, EventBus } from '@git-averse/kernel';

import { bridgeEvents } from './methods.js';

function setup() {
  const events = new EventBus<OpEvents>();
  const sent: { event: string; payload: unknown; scope: unknown }[] = [];
  const handle = bridgeEvents(
    { events },
    {
      emit: (event, payload, scope) => {
        sent.push({ event, payload, scope });
      },
    },
  );
  return { events, sent, handle };
}

const description = { key: 'k', fallback: 'Do it' };

describe('bridgeEvents', () => {
  it('scopes output, progress and finish to the repository of op.started', () => {
    const { events, sent } = setup();
    events.emit('op.started', { opId: 'o1', repoId: 'R1', type: 'stage', description });
    events.emit('op.started', { opId: 'o2', repoId: 'R2', type: 'tag.create', description });
    events.emit('op.output', { opId: 'o2', stream: 'stdout', text: 'two' });
    events.emit('op.progress', { opId: 'o1', progress: { phase: 'p' } });
    events.emit('op.finished', { opId: 'o1', result: 'ok', warnings: [] });
    events.emit('journal.changed', { repoId: 'R1' });
    expect(sent.map((s) => [s.event, (s.scope as { repoId: string }).repoId])).toEqual([
      ['op.started', 'R1'],
      ['op.started', 'R2'],
      ['op.output', 'R2'],
      ['op.progress', 'R1'],
      ['op.finished', 'R1'],
      ['journal.changed', 'R1'],
    ]);
  });

  it('drops output, progress and finish of operations it never saw start', () => {
    const { events, sent } = setup();
    events.emit('op.output', { opId: 'ghost', stream: 'stderr', text: 'x' });
    events.emit('op.progress', { opId: 'ghost', progress: { phase: 'p' } });
    events.emit('op.finished', { opId: 'ghost', result: 'ok', warnings: [] });
    expect(sent).toEqual([]);
  });

  it('forgets an operation when it finishes', () => {
    const { events, sent } = setup();
    events.emit('op.started', { opId: 'o1', repoId: 'R', type: 'stage', description });
    events.emit('op.finished', { opId: 'o1', result: 'ok', warnings: [] });
    events.emit('op.output', { opId: 'o1', stream: 'stdout', text: 'late' });
    expect(sent.map((s) => s.event)).toEqual(['op.started', 'op.finished']);
  });

  it('maps errors and warnings of op.finished to DTOs', () => {
    const { events, sent } = setup();
    events.emit('op.started', { opId: 'o1', repoId: 'R', type: 'commit', description });
    events.emit('op.finished', {
      opId: 'o1',
      result: 'error',
      error: AppError.create({
        code: 'HookRejected',
        message: { key: 'h', fallback: 'declined' },
        details: { hookOutput: 'nope' },
      }),
      warnings: [{ code: 'w.x', message: { key: 'w', fallback: 'careful' } }],
    });
    expect(sent[1]?.payload).toMatchObject({
      opId: 'o1',
      result: 'error',
      error: { code: 'HookRejected', details: { hookOutput: 'nope' } },
      warnings: [{ code: 'w.x', message: { key: 'w', fallback: 'careful' } }],
    });
  });

  it('redacts credentials in output text (hooks and git echo what they are given)', () => {
    const { events, sent } = setup();
    events.emit('op.started', { opId: 'o', repoId: 'R', type: 'submodule.add', description });
    events.emit('op.output', {
      opId: 'o',
      stream: 'stderr',
      text: "Cloning into 'lib' from https://me:hunter2pass@example.com/lib.git...\n",
    });
    const text = (sent[1]?.payload as { text: string }).text;
    expect(text).not.toContain('hunter2pass');
    expect(text).toContain('example.com/lib.git');
  });

  it('keeps chunk order and does not merge output chunks', () => {
    const { events, sent } = setup();
    events.emit('op.started', { opId: 'o', repoId: 'R', type: 'commit', description });
    for (const t of ['a', 'b', 'c'])
      events.emit('op.output', { opId: 'o', stream: 'stdout', text: t });
    expect(sent.slice(1).map((s) => (s.payload as { text: string }).text)).toEqual(['a', 'b', 'c']);
  });

  it('release stops forwarding and clears state', () => {
    const { events, sent, handle } = setup();
    events.emit('op.started', { opId: 'o', repoId: 'R', type: 'commit', description });
    handle.release();
    events.emit('op.output', { opId: 'o', stream: 'stdout', text: 'x' });
    events.emit('journal.changed', { repoId: 'R' });
    expect(sent).toHaveLength(1);
    expect(events.size).toBe(0);
  });
});
