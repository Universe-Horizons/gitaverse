/** GnuPG port for commit signing setup (F-149; `adapter-gpg` implements it with `gpg --with-colons`). */
import type { AsyncResult, CallOptions, Secret } from '@git-averse/kernel';

/** A secret key from the user's keyring. */
export interface GpgKey {
  /** Long key id (16 hex digits), as accepted by `user.signingkey`. */
  readonly keyId: string;
  readonly fingerprint: string;
  /** User ids (`Name (comment) <email>`), primary first. */
  readonly userIds: readonly string[];
  /** Public key algorithm, e.g. `ed25519`, `rsa4096`. */
  readonly algorithm: string;
  /** Unix seconds. */
  readonly created: number;
  /** Unix seconds; absent when the key does not expire. */
  readonly expires?: number;
  /** The key (or a subkey) has the signing capability. */
  readonly canSign: boolean;
  readonly validity: 'valid' | 'expired' | 'revoked' | 'invalid' | 'unknown';
}

/** Parameters of a new key. */
export interface GpgKeySpec {
  readonly name: string;
  readonly email: string;
  readonly comment?: string;
  /** Default `ed25519`. */
  readonly algorithm?: 'ed25519' | 'rsa3072' | 'rsa4096';
  /** Days until expiry; `null` or absent: never expires. */
  readonly expiresInDays?: number | null;
  /** Absent: an unprotected key (gpg `%no-protection`). */
  readonly passphrase?: Secret;
}

/** Talks to the GnuPG installation. */
export interface GpgPort {
  /** @returns Err with `NotFound` when gpg is not installed. */
  listSecretKeys(o?: CallOptions): AsyncResult<readonly GpgKey[]>;
  /**
   * Generates a key in the user's keyring.
   *
   * @returns the generated key; Err with `NotFound` when gpg is missing, `InvalidArgument` for
   * an unusable spec, `Io` when gpg fails.
   */
  generateKey(spec: GpgKeySpec, o?: CallOptions): AsyncResult<GpgKey>;
  /** @returns the gpg version string, or `null` when gpg is not installed. */
  version(o?: CallOptions): AsyncResult<string | null>;
}
