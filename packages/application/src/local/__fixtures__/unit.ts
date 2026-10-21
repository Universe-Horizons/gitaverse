/**
 * Unit-test support: a command context over an in-memory scenario (read ports) and scripted
 * write ports that record every call (argument mapping) and answer what a test scripts.
 */
import { createTestSession, type TestSession } from '@git-averse/application-testing';
import { ok } from '@git-averse/kernel';
import type {
  BranchPort,
  CommitPort,
  HooksPort,
  MaintenancePort,
  ReadEngine,
  RefUpdatePort,
  ResetPort,
  RevertPort,
  StashPort,
  SubmodulePort,
  TagPort,
  WorkingTreePort,
  WorktreePort,
  WriteEngine,
} from '@git-averse/ports';
import {
  scenarioBuilder,
  scriptedPort,
  type ScenarioData,
  type ScriptedPort,
} from '@git-averse/testing';

import type { CommandContext, OutputChunk } from '../../commands/index.js';

/** Every write port as a scripted stub. */
export interface ScriptedWrite {
  readonly workingTree: ScriptedPort<WorkingTreePort>;
  readonly commit: ScriptedPort<CommitPort>;
  readonly branch: ScriptedPort<BranchPort>;
  readonly tag: ScriptedPort<TagPort>;
  readonly stash: ScriptedPort<StashPort>;
  readonly reset: ScriptedPort<ResetPort>;
  readonly revert: ScriptedPort<RevertPort>;
  readonly refUpdate: ScriptedPort<RefUpdatePort>;
  readonly worktree: ScriptedPort<WorktreePort>;
  readonly submodule: ScriptedPort<SubmodulePort>;
  readonly hooks: ScriptedPort<HooksPort>;
  readonly maintenance: ScriptedPort<MaintenancePort>;
}

/** Fresh scripted write ports. */
export function scriptedWrite(): ScriptedWrite {
  return {
    workingTree: scriptedPort<WorkingTreePort>('workingTree'),
    commit: scriptedPort<CommitPort>('commit'),
    branch: scriptedPort<BranchPort>('branch'),
    tag: scriptedPort<TagPort>('tag'),
    stash: scriptedPort<StashPort>('stash'),
    reset: scriptedPort<ResetPort>('reset'),
    revert: scriptedPort<RevertPort>('revert'),
    refUpdate: scriptedPort<RefUpdatePort>('refUpdate'),
    worktree: scriptedPort<WorktreePort>('worktree'),
    submodule: scriptedPort<SubmodulePort>('submodule'),
    hooks: scriptedPort<HooksPort>('hooks'),
    maintenance: scriptedPort<MaintenancePort>('maintenance'),
  };
}

/** The default scenario: two commits, branches, tags, a remote branch, stashes, a worktree. */
export function defaultScenario(): ScenarioData {
  return scenarioBuilder({ path: '/repo' })
    .commit('a', { files: { 'a.txt': 'a\n', 'b.txt': 'b\n', 'src/x.ts': 'x\n' } })
    .commit('b', { files: { 'a.txt': 'a2\n' } })
    .branch('feature', { at: 'a' })
    .tag('v1', { at: 'a' })
    .tag('v2', { at: 'b', message: 'Release 2\n\nNotes.' })
    .remoteBranch('origin', 'main', { at: 'a' })
    .stash({ message: 'one', files: { 'a.txt': 's1\n' } })
    .stash({ message: 'two', files: { 'b.txt': 's2\n' } })
    .linkedWorktree('/wt/one', { branch: 'feature' })
    .build();
}

/** A command context plus what it recorded. */
export interface UnitContext {
  readonly ctx: CommandContext;
  readonly outputs: OutputChunk[];
  readonly session: TestSession;
  readonly write: ScriptedWrite;
  dispose(): Promise<void>;
}

/** Builds a context over `data` with scripted write ports (and optional read overrides). */
export async function unitContext(
  data: ScenarioData = defaultScenario(),
  o: { readonly signal?: AbortSignal; readonly read?: Partial<ReadEngine> } = {},
): Promise<UnitContext> {
  const write = scriptedWrite();
  const session = await createTestSession({ readModel: data, write });
  // The session engine has every read port from the model and every write port scripted above.
  const base = session.engine as ReadEngine & WriteEngine;
  const engine: ReadEngine & WriteEngine = { ...base, ...o.read };
  const outputs: OutputChunk[] = [];
  const ctx: CommandContext = {
    session,
    engine,
    signal: o.signal ?? new AbortController().signal,
    output: (c) => outputs.push(c),
    progress: () => undefined,
    logger: session.logger,
  };
  return { ctx, outputs, session, write, dispose: () => session.dispose() };
}

/** `ok(undefined)` as a scripted return value. */
export const done = ok(undefined);
