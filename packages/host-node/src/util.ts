/** Small helpers shared by the config and the CLI. */

/** Whether `value` is one of `list` (a type guard that needs no assertion). */
export function isOneOf<T extends string>(list: readonly T[], value: string): value is T {
  return list.some((item) => item === value);
}
