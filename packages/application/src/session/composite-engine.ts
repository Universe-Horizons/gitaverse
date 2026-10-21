/**
 * `createCompositeEngine`: one `GitEngine` routed over several partial engines (Composite
 * pattern, architecture.md §5).
 */
import {
  abortReason,
  createResultStream,
  err,
  invariant,
  ok,
  onAbort,
  type Result,
  type ResultStream,
  type StreamSummary,
} from '@git-averse/kernel';
import type { GitCapabilities, GitEngine } from '@git-averse/ports';

/** Every port slot of a `GitEngine` (everything except `capabilities` and `dispose`). */
export const enginePortKeys = [
  'discovery',
  'graph',
  'log',
  'refs',
  'status',
  'diff',
  'blob',
  'history',
  'config',
  'workingTree',
  'commit',
  'branch',
  'tag',
  'stash',
  'reset',
  'revert',
  'refUpdate',
  'worktree',
  'submodule',
  'hooks',
  'maintenance',
] as const satisfies readonly (keyof GitEngine)[];

type PortKey = (typeof enginePortKeys)[number];

type AnyMethod = (...args: readonly unknown[]) => unknown;

/**
 * Builds a `GitEngine` whose ports are routed over `delegates` in order.
 *
 * - Each port goes to the delegates that provide it, in order; a write port no delegate
 *   provides is absent.
 * - Each call goes to the first delegate whose port has the method. When it answers
 *   `Err(Unsupported)` the call falls through to the next one: for an `AsyncResult` method on
 *   the result, for a `ResultStream` method (such as `graph.stream`) when the stream ends with
 *   `Err(Unsupported)` before yielding anything. The last delegate's answer is final.
 * - `capabilities` are `caps`; `dispose()` disposes every distinct delegate once, never rejects.
 *
 * A required read port that no delegate provides is a configuration defect (invariant).
 */
export function createCompositeEngine(
  delegates: readonly Partial<GitEngine>[],
  caps: GitCapabilities,
): GitEngine {
  const ports: Partial<Record<PortKey, object>> = {};
  for (const key of enginePortKeys) {
    const providers = delegates
      .map((d) => d[key])
      .filter((p): p is NonNullable<typeof p> => isPresent(p));
    if (providers.length > 0) ports[key] = routePort(providers);
  }
  const required = [
    'discovery',
    'graph',
    'log',
    'refs',
    'status',
    'diff',
    'blob',
    'history',
    'config',
  ] as const;
  for (const key of required) {
    invariant(ports[key] !== undefined, `createCompositeEngine: no delegate provides ${key}`);
  }
  let disposing: Promise<void> | undefined;
  const engine = {
    ...ports,
    capabilities: caps,
    dispose: (): Promise<void> => {
      disposing ??= (async () => {
        const unique = [...new Set(delegates)];
        await Promise.allSettled(
          unique.map(async (d) => {
            await d.dispose?.();
          }),
        );
      })();
      return disposing;
    },
  };
  // Every required port was checked above; optional ports are present only when provided.
  return engine as GitEngine;
}

/** A port object whose methods route over `providers` with `Unsupported` fallback. */
function routePort(providers: readonly object[]): object {
  if (providers.length === 1) return providers[0] ?? {};
  const port: Record<string, AnyMethod> = {};
  for (const name of methodNames(providers)) {
    const candidates = providers.filter((p) => typeof methodOf(p, name) === 'function');
    port[name] = (...args: readonly unknown[]): unknown => callWithFallback(candidates, name, args);
  }
  return port;
}

function callWithFallback(
  candidates: readonly object[],
  name: string,
  args: readonly unknown[],
): unknown {
  const call = (i: number): unknown => {
    const target = candidates[i];
    const fn = target === undefined ? undefined : methodOf(target, name);
    if (target === undefined || fn === undefined) return undefined;
    return fn.apply(target, [...args]);
  };
  const first = call(0);
  if (candidates.length === 1) return first;
  if (isResultStream(first)) return fallbackStream(first, candidates.length, (i) => call(i));
  if (isThenable(first)) {
    return (async () => {
      let result: unknown = await first;
      for (let i = 1; i < candidates.length && isUnsupported(result); i++) {
        result = await call(i);
      }
      return result;
    })();
  }
  return first;
}

/** Iterates `first`; when it ends with `Unsupported` before yielding, continues with the next. */
function fallbackStream(
  first: ResultStream<unknown>,
  count: number,
  call: (i: number) => unknown,
): ResultStream<unknown> {
  return createResultStream<unknown>(async (push, signal): Promise<Result<StreamSummary>> => {
    let current: ResultStream<unknown> = first;
    for (let i = 0; ;) {
      const stream = current;
      const stop = onAbort(signal, () => {
        stream.cancel();
      });
      let yielded = 0;
      try {
        for await (const item of stream) {
          await push(item);
          yielded++;
          if (signal.aborted) break;
        }
      } finally {
        stop.release();
      }
      if (signal.aborted) {
        stream.cancel();
        return err(abortReason(signal));
      }
      const completion = await current.completion;
      if (completion.ok || completion.error.code !== 'Unsupported' || yielded > 0) {
        return completion.ok
          ? ok({ count: yielded, partial: completion.value.partial })
          : completion;
      }
      i++;
      if (i >= count) return completion;
      const next = call(i);
      if (!isResultStream(next)) return completion;
      current = next;
    }
  });
}

function methodOf(target: object, name: string): AnyMethod | undefined {
  const value: unknown = Reflect.get(target, name);
  // Port members are functions by the port interfaces; anything else is not routed.
  return typeof value === 'function' ? (value as AnyMethod) : undefined;
}

/** Own and inherited method names of every provider (classes keep methods on the prototype). */
function methodNames(providers: readonly object[]): readonly string[] {
  const names = new Set<string>();
  for (const p of providers) {
    for (
      let o: object | null = p;
      o !== null && o !== Object.prototype;
      o = Reflect.getPrototypeOf(o)
    ) {
      for (const key of Reflect.ownKeys(o)) {
        if (
          typeof key === 'string' &&
          key !== 'constructor' &&
          typeof methodOf(p, key) === 'function'
        ) {
          names.add(key);
        }
      }
    }
  }
  return [...names];
}

function isThenable(x: unknown): x is PromiseLike<unknown> {
  return typeof x === 'object' && x !== null && typeof Reflect.get(x, 'then') === 'function';
}

function isResultStream(x: unknown): x is ResultStream<unknown> {
  return (
    typeof x === 'object' &&
    x !== null &&
    typeof Reflect.get(x, Symbol.asyncIterator) === 'function' &&
    typeof Reflect.get(x, 'cancel') === 'function' &&
    'completion' in x
  );
}

function isUnsupported(x: unknown): boolean {
  if (typeof x !== 'object' || x === null) return false;
  if (Reflect.get(x, 'ok') !== false) return false;
  const error: unknown = Reflect.get(x, 'error');
  return (
    typeof error === 'object' && error !== null && Reflect.get(error, 'code') === 'Unsupported'
  );
}

/** Untyped composition could put `null` in a port slot; it counts as absent (as in engineHas). */
function isPresent(port: unknown): boolean {
  return port !== undefined && port !== null;
}
