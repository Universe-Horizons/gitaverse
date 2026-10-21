/** The plain `CallOptions` of a richer options object (extra fields must not leak downstream). */
import type { CallOptions, Priority } from '@git-averse/kernel';

/** Copies `signal`, `priority`, `timeoutMs` and `correlationId`; `priority` falls back to `defaultPriority`. */
export function callOf(o: CallOptions | undefined, defaultPriority?: Priority): CallOptions {
  const priority = o?.priority ?? defaultPriority;
  return {
    ...(o?.signal === undefined ? {} : { signal: o.signal }),
    ...(priority === undefined ? {} : { priority }),
    ...(o?.timeoutMs === undefined ? {} : { timeoutMs: o.timeoutMs }),
    ...(o?.correlationId === undefined ? {} : { correlationId: o.correlationId }),
  };
}
