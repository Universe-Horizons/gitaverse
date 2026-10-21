import type { AppError, Result } from '@git-averse/kernel';

export function val<T>(r: Result<T>): T {
  if (!r.ok) throw new Error(`expected Ok, got ${r.error.code}: ${r.error.message.fallback}`);
  return r.value;
}

export function bad<T>(r: Result<T>): AppError {
  if (r.ok) throw new Error('expected Err, got Ok');
  return r.error;
}

export function code<T>(r: Result<T>): string {
  return r.ok ? 'ok' : r.error.code;
}

export const repo = { host: 'bitbucket.org', owner: 'acme', name: 'app' } as const;
