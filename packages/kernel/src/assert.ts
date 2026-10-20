/**
 * Nominal typing and defect assertions.
 *
 * These are the only sanctioned ways to throw in pure packages (coding-standards §5): a failed
 * `invariant` or a reached `assertNever` is a programming error, never an expected failure.
 */

/**
 * A nominal ("branded") type: `T` tagged with a compile-time-only brand `B`.
 *
 * Brands have no runtime representation. Values are produced only by the owning module's
 * `parseX()` smart constructor (or `unsafeX()` in tests).
 */
export type Brand<T, B extends string> = T & { readonly __brand: B };

/**
 * Marks code that must be unreachable when a union is handled exhaustively.
 *
 * @throws Error always; reaching it is a defect (a union member was not handled).
 */
export function assertNever(x: never): never {
  throw new Error(`Unreachable: unexpected value ${describe(x)}`);
}

/**
 * Asserts an invariant that the surrounding code guarantees.
 *
 * Use only for programming errors; expected failures return `Result`.
 *
 * @throws Error with `Invariant failed: <msg>` when `cond` is falsy.
 */
export function invariant(cond: unknown, msg: string): asserts cond {
  if (!cond) throw new Error(`Invariant failed: ${msg}`);
}

function describe(x: unknown): string {
  if (typeof x === 'string') return JSON.stringify(x);
  if (typeof x === 'object' && x !== null) {
    try {
      return JSON.stringify(x);
    } catch {
      // Circular or BigInt-bearing objects cannot be serialised; the type tag is enough.
      return '[object]';
    }
  }
  return String(x);
}
