/**
 * `scenario()`: a builder over real fixture repositories that opens a `TestSession` with
 * run/undo/redo/state helpers.
 */
import type { EngineFactory } from '@git-averse/application';
import {
  RepoFixture,
  makeIsolatedGitEnv,
  scenarios,
  type IsolatedGitEnv,
  type ObservableState,
  type Repo,
  type RepoFixtureBuilder,
  type ScenarioName,
} from '@git-averse/git-fixtures';
import type { AsyncResult, CallOptions } from '@git-averse/kernel';

import type { CommandResult, CommandRunner, CommandSpec } from './commands.js';
import { readModelOfRepo } from './repo-model.js';
import { createTestSession, type TestSession, type TestSessionOptions } from './test-session.js';

/** Helpers added to the session by `scenario().open()`. */
export interface ScenarioHelpers {
  run(spec: CommandSpec, o?: CallOptions): AsyncResult<CommandResult>;
  undo(o?: CallOptions): AsyncResult<CommandResult>;
  redo(o?: CallOptions): AsyncResult<CommandResult>;
  state(): Promise<ObservableState>;
}

/** What `scenario().repo(...)` needs from a fixture builder (a `RepoFixtureBuilder` fits). */
export type RepoSource = Pick<RepoFixtureBuilder, 'build'>;

/** Session options a scenario may override. */
export type ScenarioSessionOptions = Pick<
  TestSessionOptions,
  'clock' | 'watcher' | 'store' | 'write' | 'spawner'
>;

/** Fluent description of a scenario; nothing runs until `open()`. */
export interface ScenarioBuilder {
  /** A named scenario of git-fixtures, or a fixture builder (the caller owns its environment). */
  repo(name: ScenarioName | RepoSource): this;
  /** Serve the repository from an `InMemoryReadModel` built from its snapshot (default). */
  withFakes(): this;
  /** Serve it from a real engine created by `factory` (for example the git CLI engine's). */
  withRealGit(factory: EngineFactory): this;
  /** Bind the command pipeline (M-18) to the opened session. */
  withCommands(factory: (session: TestSession) => CommandRunner): this;
  /** Extra session options (clock, watcher, store, write stubs, ...). */
  configure(opts: ScenarioSessionOptions): this;
  /**
   * Builds the repository, opens the session and adds the helpers. Disposing the session removes
   * the repository (and the git environment when the scenario created it).
   */
  open(): Promise<TestSession & ScenarioHelpers>;
}

class ScenarioBuilderImpl implements ScenarioBuilder {
  #source: ScenarioName | RepoSource = 'basic';
  #factory: EngineFactory | undefined;
  #commands: ((session: TestSession) => CommandRunner) | undefined;
  #extra: ScenarioSessionOptions = {};

  repo(name: ScenarioName | RepoSource): this {
    this.#source = name;
    return this;
  }

  withFakes(): this {
    this.#factory = undefined;
    return this;
  }

  withRealGit(factory: EngineFactory): this {
    this.#factory = factory;
    return this;
  }

  withCommands(factory: (session: TestSession) => CommandRunner): this {
    this.#commands = factory;
    return this;
  }

  configure(opts: ScenarioSessionOptions): this {
    this.#extra = { ...this.#extra, ...opts };
    return this;
  }

  async open(): Promise<TestSession & ScenarioHelpers> {
    let env: IsolatedGitEnv | undefined;
    let repo: Repo | undefined;
    const cleanup = async (): Promise<void> => {
      await repo?.dispose();
      await env?.dispose();
    };
    try {
      let source: RepoSource;
      if (typeof this.#source === 'string') {
        env = await makeIsolatedGitEnv();
        source = scenarios[this.#source](RepoFixture.in(env));
      } else {
        source = this.#source;
      }
      repo = await source.build();
      const factory = this.#factory;
      const session = await createTestSession({
        ...this.#extra,
        repo,
        onDispose: cleanup,
        ...(this.#commands === undefined ? {} : { commands: this.#commands }),
        ...(factory === undefined
          ? { readModel: await readModelOfRepo(repo) }
          : { engineFactory: factory }),
      });
      // `state()` is already a session member; the command helpers forward to the bound runner
      // (looked up per call, so a runner bound later is still honoured).
      return Object.assign(session, {
        run: (spec: CommandSpec, o?: CallOptions) => session.commands.run(spec, o),
        undo: (o?: CallOptions) => session.commands.undo(o),
        redo: (o?: CallOptions) => session.commands.redo(o),
      });
    } catch (e: unknown) {
      await cleanup();
      throw e;
    }
  }
}

/** Starts a scenario description. `scenario().repo('basic').withFakes().open()`. */
export function scenario(): ScenarioBuilder {
  return new ScenarioBuilderImpl();
}
