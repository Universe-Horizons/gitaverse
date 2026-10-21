/**
 * Contract harness (ADR-0003 layer C): a port's executable specification, written once and
 * bound to every implementation (real git, `InMemoryReadModel`, the composite engine).
 */
import { describe, onTestFinished } from 'vitest';

import type { RepositoryInfo } from '@git-averse/domain';

import type { ContractScenarioName } from './scenario-names.js';

/**
 * What a binding's `make` returns for one scenario.
 *
 * `info` is the repository the port is pointed at. `repo` is the scenario's ground truth: a
 * git-fixtures `Repo` for real-git bindings, a `ScenarioData` for fakes (suites that need it
 * narrow `Subject` through `defineContract`'s second type parameter). `dispose` runs when the
 * test finishes.
 */
export interface ContractSubject<P> {
  readonly port: P;
  readonly info: RepositoryInfo;
  readonly repo: unknown;
  readonly env?: unknown;
  dispose?(): Promise<void>;
}

/** Builds the subject for a scenario; supplied by each binding. */
export type ContractMake<S> = (scenario: ContractScenarioName) => Promise<S>;

/** Options of {@link Contract.bind}. */
export interface ContractBindOptions<S> {
  readonly make: ContractMake<S>;
  /** Suffix of the describe block, e.g. `cli` or `in-memory` (default `binding`). */
  readonly label?: string;
}

/** A defined contract suite. */
export interface Contract<S> {
  readonly name: string;
  /** Registers the suite (`describe("<name> [<label>]")`) against one implementation. */
  bind(opts: ContractBindOptions<S>): void;
}

/**
 * Defines a contract suite. `body` declares tests (`it`) and calls `make(scenario)` inside them;
 * every subject created in a test is disposed when that test finishes, also on failure.
 *
 * @example
 * export const refsContract = defineContract<RefsPort>('RefsPort', (make) => {
 *   it('lists branches', async () => {
 *     const { port, info } = await make('basic');
 *     expect((await port.list(info)).ok).toBe(true);
 *   });
 * });
 */
export function defineContract<
  P,
  S extends { readonly port: P; dispose?(): Promise<void> } = ContractSubject<P>,
>(name: string, body: (make: ContractMake<S>) => void): Contract<S> {
  return {
    name,
    bind(opts) {
      describe(`${name} [${opts.label ?? 'binding'}]`, () => {
        body(async (scenario) => {
          const subject = await opts.make(scenario);
          if (subject.dispose !== undefined) {
            onTestFinished(async () => {
              await subject.dispose?.();
            });
          }
          return subject;
        });
      });
    },
  };
}
