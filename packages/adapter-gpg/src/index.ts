/**
 * @git-averse/adapter-gpg (module M-22): `GpgPort` over `ProcessSpawnerPort`.
 *
 * Public API as planned: `GpgCli`, `parseColons`; `GpgCliOptions` names the constructor's `opts`.
 *
 * Notes and deviations from the plan's sketch:
 *
 * 1. `GpgCliOptions` adds an optional `clock` (`TimerSource`). With it `o.timeoutMs` is enforced
 *    here and fails with `Timeout`; without it the spawner enforces the deadline and the killed
 *    gpg surfaces as `Io`. Hosts should pass their `ClockPort`.
 * 2. `GpgKey.userIds` keeps gpg's own order: the colon listing does not mark the primary user id.
 * 3. The child env is `env.inherited` + `LC_ALL=C` (+ `GNUPGHOME` only when `homeDir` is set);
 *    `generateKey` reads the new fingerprint from `--status-fd 1` (`KEY_CREATED`) and then lists
 *    that key.
 */
export { GpgCli, type GpgCliOptions } from './gpg-cli.js';
export { parseColons } from './colons.js';
