/**
 * @git-averse/adapter-credentials (module M-26): `GitCredentialStore`, `InMemorySessionStore`,
 * `RememberedHosts` and `SshKeyService`.
 *
 * Deviations from the plan's sketch:
 *
 * 1. `CredentialStorePort` and `GitCredential` are declared in this package (`types.ts`) because
 *    the 0.3 port extension step has not added them to `@git-averse/ports`; the shape is the
 *    one the plan describes (`fill/approve/reject/forgetAll`). Move them to ports when that
 *    step lands; nothing else changes.
 * 2. `fill` returns `GitCredential | null` (`null`: nothing stored and no prompt possible, git's
 *    "terminal prompts disabled" failure); `approve` without username or password is
 *    `InvalidArgument` (git would silently ignore it).
 * 3. Constructors take a `deps` object (`spawner`, `env`, `documents`/`fs`, optional `clock`)
 *    plus an options object. The remembered-hosts list lives in a `DocumentStorePort` document
 *    (`credentials/remembered-hosts`), never containing secrets. The plan's `may_import` has no
 *    `git-cli-exec` edge, so the git environment is built here (`git-env.ts`) as a mirror of the
 *    ADR-0002 allowlist: allowlisted inherited variables (never `GIT_DIR`, `GIT_CONFIG*`,
 *    `GIT_TRACE*`, ...), then caller-supplied extras (e.g. an askpass bridge), then the pinned
 *    `GIT_TERMINAL_PROMPT=0` and `LC_ALL=C`. An `approve` that is cancelled or times out still
 *    remembers the host, because git may already have stored the credential.
 * 4. `SshKeyService.list` returns `SshKeyInfo` (fingerprint, private key presence and
 *    passphrase protection) rather than application's `SshPublicKey`; `generate` stages the pair
 *    under a hidden name and renames it into place; a passphrase uses a temporary
 *    `SSH_ASKPASS` script (`SSH_ASKPASS_REQUIRE=force`, OpenSSH 8.4+) because `-N` would put it
 *    in argv. `~/.ssh` is created with the process umask (the file system port has no mode).
 * 5. `agentStatus` reports detected agents (`SSH_AUTH_SOCK` via `ssh-add -l`; Windows OpenSSH
 *    service/pipe; Pageant through `tasklist`) and `GIT_SSH_COMMAND`/`GIT_SSH`, but changes
 *    nothing: `GIT_SSH_COMMAND` is never set, altered or removed in any child environment.
 */
export {
  GitCredentialStore,
  type GitCredentialStoreDeps,
  type GitCredentialStoreOptions,
} from './git-credential-store.js';
export {
  InMemorySessionStore,
  type InMemorySessionStoreOptions,
} from './in-memory-session-store.js';
export {
  REMEMBERED_HOSTS_DOCUMENT,
  RememberedHosts,
  type RememberedHost,
} from './remembered-hosts.js';
export { credentialFromUrl, encodeCredential, parseCredentialOutput } from './protocol.js';
export {
  SshKeyService,
  parseAgentList,
  resolveKeySpec,
  type SshKeyServiceDeps,
  type SshKeyServiceOptions,
} from './ssh-key-service.js';
export { fingerprintOf, isPrivateKeyEncrypted, parsePubFile } from './ssh-keys.js';
export {
  PASSPHRASE_VARIABLE,
  askpassScriptText,
  createTempAskpass,
  type AskpassFactory,
  type AskpassScript,
} from './askpass.js';
export type {
  AgentKey,
  CredentialStorePort,
  GitCredential,
  SshAgentInfo,
  SshAgentStatus,
  SshKeyInfo,
  SshKeySpec,
} from './types.js';
