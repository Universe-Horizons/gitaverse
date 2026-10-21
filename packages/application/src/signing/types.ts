/** Records of the signing service (F-049 signing setup, F-050 SSH signing, F-054 badges). */
import type { SignatureStatus } from '@git-averse/domain';
import type { GpgKey } from '@git-averse/ports';

/** `gpg.format` values the service writes. */
export type SigningFormat = 'openpgp' | 'ssh';

/** Where the configuration is written. */
export type SigningScope = 'local' | 'global';

/** Input of `SigningService.configure` (also the params of the `signing.configure` command). */
export interface SigningConfig {
  readonly format: SigningFormat;
  /** GPG key id/fingerprint, SSH public key file path, or a literal SSH public key. */
  readonly key: string;
  /** `gpg.program` (openpgp) or `gpg.ssh.program` (ssh); left untouched when absent. */
  readonly program?: string;
  readonly signCommits: boolean;
  readonly signTags: boolean;
  readonly scope: SigningScope;
  /**
   * Additive: value for `gpg.ssh.allowedSignersFile`. `SigningService.configure` fills in a
   * default for SSH when git has none; the command writes it only when present.
   */
  readonly allowedSignersFile?: string;
}

/** What `signing.configure` records so it can be undone. */
export interface SigningConfigureOutcome {
  readonly scope: SigningScope;
  /** Value of every written key in `scope` before the command; `null` when it was not set. */
  readonly previous: Readonly<Record<string, string | null>>;
  /** Value of every written key after the command. */
  readonly written: Readonly<Record<string, string>>;
}

/** A problem `status` found. */
export interface SigningProblem {
  readonly code:
    | 'gpgMissing'
    | 'noSigningKey'
    | 'keyNotInKeyring'
    | 'allowedSignersNotConfigured'
    | 'allowedSignersFileMissing'
    | 'unsupportedFormat';
  readonly message: string;
}

/** The effective signing configuration of a repository and what is missing. */
export interface SigningStatus {
  /** `gpg.format` (default `openpgp`); `x509` is reported but not configurable here. */
  readonly format: SigningFormat | 'x509' | 'unknown';
  readonly signingKey: string | null;
  readonly signCommits: boolean;
  readonly signTags: boolean;
  /** `gpg.program` (openpgp, x509) or `gpg.ssh.program` (ssh). */
  readonly program: string | null;
  readonly allowedSignersFile: string | null;
  readonly gpg: { readonly available: boolean; readonly version: string | null };
  readonly problems: readonly SigningProblem[];
}

/** A public key file from `~/.ssh`. */
export interface SshPublicKey {
  /** Absolute path of the `.pub` file. */
  readonly path: string;
  /** File name without `.pub`. */
  readonly name: string;
  /** `ssh-ed25519`, `ecdsa-sha2-nistp256`, `sk-ssh-ed25519@openssh.com`, `ssh-rsa`, ... */
  readonly type: string;
  /** Base64 key blob. */
  readonly key: string;
  readonly comment: string;
  /** `type key [comment]`, as accepted by `allowedSigners.add` and `user.signingkey` (`key::`). */
  readonly publicKey: string;
}

/** One principal line of an allowed signers file. */
export interface AllowedSigner {
  readonly principals: readonly string[];
  /** Raw options (`namespaces="git",valid-after="..."`), when present. */
  readonly options?: string;
  readonly keyType: string;
  readonly key: string;
  readonly comment?: string;
  /** 1-based line number. */
  readonly line: number;
}

export type { GpgKey, SignatureStatus };
