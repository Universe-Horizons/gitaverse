/** Size of a repository's object store, for before/after reporting. */
import type { AsyncResult, CallOptions } from '@git-averse/kernel';
import { ok } from '@git-averse/kernel';
import type { FileSystemPort } from '@git-averse/ports';

/** Directory entries visited at most; beyond it the size is not reported (huge stores). */
export const maxMeasuredEntries = 200_000;

/**
 * Total size in bytes of the files below `dir` (symbolic links are not followed). `Ok(null)` when
 * the directory is missing, unreadable, the walk exceeds `maxMeasuredEntries`, or `o` aborts.
 */
export async function directorySize(
  fs: Pick<FileSystemPort, 'readDir' | 'stat'>,
  dir: string,
  join: (a: string, b: string) => string,
  o?: CallOptions,
): AsyncResult<number | null> {
  let total = 0;
  let visited = 0;
  const pending = [dir];
  while (pending.length > 0) {
    if (o?.signal?.aborted === true) return ok(null);
    const current = pending.pop();
    if (current === undefined) break;
    const entries = await fs.readDir(current, o);
    if (!entries.ok) return ok(null);
    for (const e of entries.value) {
      if (++visited > maxMeasuredEntries) return ok(null);
      const p = join(current, e.name);
      if (e.kind === 'directory') pending.push(p);
      else if (e.kind === 'file') {
        const st = await fs.stat(p, o);
        if (st.ok && st.value !== null) total += st.value.size;
      }
    }
  }
  return ok(total);
}
