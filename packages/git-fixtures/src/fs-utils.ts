import { rm } from 'node:fs/promises';

/** Error codes that mean "a handle is still open"; common on Windows (antivirus, indexers, watchers). */
const retryableCodes = new Set(['EBUSY', 'EPERM', 'ENOTEMPTY', 'EACCES']);

export interface RemoveOptions {
  /** Maximum number of attempts, first one included. Default 8. */
  readonly attempts?: number;
  /** Delay before the second attempt; doubles on every retry up to 1 s. Default 25 ms. */
  readonly delayMs?: number;
  /** Removal primitive, replaceable so the retry loop is testable without a real locked file. */
  readonly remove?: (path: string) => Promise<void>;
  /** Sleep primitive, replaceable for tests. */
  readonly sleep?: (ms: number) => Promise<void>;
}

const defaultRemove = (path: string): Promise<void> => rm(path, { recursive: true, force: true });
const defaultSleep = (ms: number): Promise<void> =>
  new Promise((resolve) => {
    setTimeout(resolve, ms);
  });

function errorCode(e: unknown): string | undefined {
  if (typeof e === 'object' && e !== null && 'code' in e) {
    const code = (e as { readonly code: unknown }).code; // narrowed to an object with `code` above
    return typeof code === 'string' ? code : undefined;
  }
  return undefined;
}

/**
 * Removes a directory tree, retrying on EBUSY/EPERM/ENOTEMPTY/EACCES with exponential back-off.
 * Missing paths are not an error. Rethrows the last error once the attempts are used up.
 */
export async function removeWithRetry(path: string, o: RemoveOptions = {}): Promise<void> {
  const attempts = Math.max(1, o.attempts ?? 8);
  const remove = o.remove ?? defaultRemove;
  const sleep = o.sleep ?? defaultSleep;
  let delay = o.delayMs ?? 25;
  for (let attempt = 1; ; attempt++) {
    try {
      await remove(path);
      return;
    } catch (e) {
      const code = errorCode(e);
      if (attempt >= attempts || code === undefined || !retryableCodes.has(code)) throw e;
      await sleep(delay);
      delay = Math.min(delay * 2, 1000);
    }
  }
}

/** True when `GIT_AVERSE_TEST_KEEP_TMP=1`: temporary directories are left behind for inspection. */
export function keepTemporaryFiles(
  parent: Readonly<Record<string, string | undefined>> = process.env,
): boolean {
  return parent['GIT_AVERSE_TEST_KEEP_TMP'] === '1';
}
