import type { AppError } from '@git-averse/kernel';

/** The English text of an error with its `{params}` filled in. */
export function render(e: AppError): string {
  return e.message.fallback.replace(/\{(\w+)\}/g, (_m, k: string) =>
    String(e.message.params?.[k] ?? `{${k}}`),
  );
}
