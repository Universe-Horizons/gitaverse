import { describe, expect, it } from 'vitest';

import * as kernel from './index.js';

describe('@git-averse/kernel barrel', () => {
  it('exports exactly the planned runtime values', () => {
    expect(Object.keys(kernel).sort()).toEqual(
      [
        'AbortedError',
        'AppError',
        'ByteBoundedLru',
        'ByteBudget',
        'EventBus',
        'Lru',
        'REDACTED',
        'Result',
        'STDERR_TAIL_MAX',
        'SingleValueCache',
        'abortReason',
        'assertNever',
        'createLogger',
        'createResultStream',
        'deferred',
        'err',
        'errorCodes',
        'invariant',
        'linkSignals',
        'logLevels',
        'noopMetrics',
        'ok',
        'onAbort',
        'redact',
        'secret',
        'singleFlight',
        'throwIfAborted',
        'timeoutSignal',
        'yieldEvery',
      ].sort(),
    );
  });

  it('does not export internal helpers', () => {
    expect('redactText' in kernel).toBe(false);
  });
});
