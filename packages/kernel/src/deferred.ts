/** A promise together with its settle functions (Node 18 replacement for `Promise.withResolvers`). */
export interface Deferred<T> {
  readonly promise: Promise<T>;
  resolve(value: T): void;
  reject(reason: unknown): void;
}

/** Creates a {@link Deferred}. Settling more than once is a no-op, as with any promise. */
export function deferred<T>(): Deferred<T> {
  // Definitely assigned: the Promise executor runs synchronously inside the constructor.
  let resolve!: (value: T) => void;
  let reject!: (reason: unknown) => void;
  const promise = new Promise<T>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}
