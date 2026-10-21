/**
 * Credential and SSH types of this package.
 *
 * `CredentialStorePort` is declared here, not in `@git-averse/ports`: the 0.3 port extension step
 * (round-1-report.md, open issue 2) has not amended the ports package yet and this module may only
 * touch its own directory. It is structurally identical to what the port will be and can be moved
 * without changing any caller.
 */
import type { AsyncResult, CallOptions, Secret } from '@git-averse/kernel';

/** The attributes of the git credential protocol (gitcredentials(7)) this core uses. */
export interface GitCredential {
  /** `https`, `http`, `ssh`, ... (lower case). */
  readonly protocol: string;
  /** Host name, with `:port` when the URL had one (lower case). */
  readonly host: string;
  /** Path without the leading slash; only helpers with `credential.useHttpPath` use it. */
  readonly path?: string;
  readonly username?: string;
  readonly password?: Secret;
  /** Unix seconds after which `password` is stale (`password_expiry_utc`). */
  readonly passwordExpiryUtc?: number;
  /** OAuth refresh token handed out by helpers such as git-credential-manager. */
  readonly oauthRefreshToken?: Secret;
}

/** Where credentials for remote operations come from and go to. */
export interface CredentialStorePort {
  /**
   * Looks up the credential for `url`.
   *
   * @returns `null` when nothing is stored (and no prompt is possible); Err with
   * `InvalidArgument` for an unusable URL, `NotFound` when git is missing, `Io` when git or a
   * helper fails.
   */
  fill(url: string, o?: CallOptions): AsyncResult<GitCredential | null>;
  /** Stores `cred` after a successful authentication (needs `username` and `password`). */
  approve(cred: GitCredential, o?: CallOptions): AsyncResult<void>;
  /** Erases `cred` after a failed authentication; succeeds when nothing matched. */
  reject(cred: GitCredential, o?: CallOptions): AsyncResult<void>;
  /** Erases every credential this store remembers having approved. */
  forgetAll(o?: CallOptions): AsyncResult<void>;
}

/** A key pair (or lone public key) found in `~/.ssh`. */
export interface SshKeyInfo {
  /** File name without `.pub`. */
  readonly name: string;
  /** Absolute path of the private key file (whether or not it exists). */
  readonly path: string;
  /** Absolute path of the `.pub` file. */
  readonly publicPath: string;
  /** `ssh-ed25519`, `ssh-rsa`, `ecdsa-sha2-nistp256`, `sk-ssh-ed25519@openssh.com`, ... */
  readonly type: string;
  /** Base64 key blob. */
  readonly key: string;
  readonly comment: string;
  /** `type key [comment]`. */
  readonly publicKey: string;
  /** `SHA256:<base64 without padding>`, as printed by `ssh-keygen -l`. */
  readonly fingerprint: string;
  /** The private key file exists next to the `.pub` file. */
  readonly hasPrivateKey: boolean;
  /** The private key is passphrase protected; `null` when unknown (no file, unreadable, unknown format). */
  readonly encrypted: boolean | null;
}

/** Parameters of a new SSH key pair. */
export interface SshKeySpec {
  /** File name in `~/.ssh` (no directory part); default `id_<type>`. */
  readonly name?: string;
  /** Default `ed25519`. */
  readonly type?: 'ed25519' | 'rsa' | 'ecdsa';
  /** rsa: 2048..16384 (default 3072); ecdsa: 256, 384 or 521 (default 256); ignored for ed25519. */
  readonly bits?: number;
  readonly comment?: string;
  /** Absent: an unprotected key. At least 5 characters (ssh-keygen's rule). */
  readonly passphrase?: Secret;
  /** Replace an existing key pair of that name (default: fail with `WouldOverwrite`). */
  readonly overwrite?: boolean;
}

/** One agent identity as listed by `ssh-add -l`. */
export interface AgentKey {
  readonly bits: number;
  readonly fingerprint: string;
  readonly comment: string;
  /** `ED25519`, `RSA`, ... */
  readonly type: string;
}

/** An SSH agent found on this machine. */
export interface SshAgentInfo {
  readonly kind: 'ssh-agent' | 'windows-openssh' | 'pageant';
  /** Reachable right now. */
  readonly running: boolean;
  /** Socket path (`SSH_AUTH_SOCK`), when one is used. */
  readonly socket?: string;
  /** Loaded identities; `null` when they could not be listed (pageant, no `ssh-add`). */
  readonly keys: readonly AgentKey[] | null;
  /** Windows `ssh-agent` service state, when it was queried. */
  readonly service?: 'running' | 'stopped' | 'not-installed' | 'unknown';
}

/** What `SshKeyService.agentStatus` found. Purely informational: nothing is ever configured. */
export interface SshAgentStatus {
  readonly platform: 'linux' | 'win32' | 'darwin';
  readonly agents: readonly SshAgentInfo[];
  /** At least one agent is running. */
  readonly available: boolean;
  /** `GIT_SSH_COMMAND` as the user set it; it always wins over anything detected here. */
  readonly gitSshCommand?: string;
  /** `GIT_SSH` is a PuTTY `plink`, which authenticates through Pageant. */
  readonly usesPlink: boolean;
}
