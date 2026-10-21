/** `SigningService`: Facade over GPG, SSH keys, git signing config and allowed signers. */
import type { Identity, Oid, SignatureStatus } from '@git-averse/domain';
import { ok, type AsyncResult, type CallOptions, type Result } from '@git-averse/kernel';
import {
  engineHas,
  type EnvPort,
  type FileSystemPort,
  type GpgKey,
  type GpgKeySpec,
  type GpgPort,
} from '@git-averse/ports';

import type { CommandExecutor, CommandResult, Warning } from '../commands/index.js';
import type { RepositorySession } from '../session/index.js';

import {
  addSigner,
  parseAllowedSigners,
  parsePublicKey,
  removeSigner,
  validatePrincipal,
} from './allowed-signers.js';
import { applyPreset, parseSigningConfig, signingKeys } from './configure.js';
import { abortedErr, fail } from './errors.js';
import { joinNative, parentDir, resolveConfigured } from './paths.js';
import { listSshPublicKeys } from './ssh-keys.js';
import type {
  AllowedSigner,
  SigningConfig,
  SigningProblem,
  SigningStatus,
  SshPublicKey,
} from './types.js';

/** What the service uses of a session (every `RepositorySession` is one). */
export type SigningSession = Pick<RepositorySession, 'info' | 'engine'>;

/** Dependencies of {@link SigningService}. */
export interface SigningServiceDeps {
  readonly gpg: GpgPort;
  readonly fs: FileSystemPort;
  readonly env: EnvPort;
  /**
   * Additive: the command pipeline. With it `configure` runs as the journaled, undoable
   * `signing.configure` command inside the write lock; without it the preset is applied
   * directly (no lock, no journal), which is what the unit tests of the service use.
   */
  readonly executor?: Pick<CommandExecutor, 'run'>;
}

/** Operations on the allowed signers file of a repository. */
export interface AllowedSignersApi {
  read(session: SigningSession, o?: CallOptions): AsyncResult<readonly AllowedSigner[]>;
  /** Adds `key` (an SSH public key line) for `identity.email`; a no-op when already present. */
  add(session: SigningSession, identity: Identity, key: string, o?: CallOptions): AsyncResult<void>;
  /** Removes `identity.email` from the file; a no-op when absent. */
  remove(session: SigningSession, identity: Identity, o?: CallOptions): AsyncResult<void>;
}

const isHex = /^(?:0x)?[0-9A-Fa-f]{8,64}$/;

/** Facade over GPG, SSH keys, git signing config and allowed signers (F-049, F-050, F-054). */
export class SigningService {
  readonly #deps: SigningServiceDeps;
  readonly allowedSigners: AllowedSignersApi;
  /** Counter for the fabricated `opId` of presets applied without an executor. */
  #directOps = 0;

  constructor(deps: SigningServiceDeps) {
    this.#deps = deps;
    this.allowedSigners = {
      read: (s, o) => this.#readSigners(s, o),
      add: (s, i, k, o) => this.#addSigner(s, i, k, o),
      remove: (s, i, o) => this.#removeSigner(s, i, o),
    };
  }

  /** The effective signing configuration and what is missing for it to work. */
  async status(session: SigningSession, o?: CallOptions): AsyncResult<SigningStatus> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const listed = await session.engine.config.list(session.info, o);
    if (!listed.ok) return listed;
    const cfg = new Map<string, string>();
    for (const e of listed.value) cfg.set(e.key.toLowerCase(), e.value);
    const get = (k: string): string | null => cfg.get(k.toLowerCase()) ?? null;

    const rawFormat = (get(signingKeys.format) ?? 'openpgp').toLowerCase();
    const format =
      rawFormat === 'openpgp' || rawFormat === 'ssh' || rawFormat === 'x509'
        ? rawFormat
        : 'unknown';
    const signingKey = get(signingKeys.signingKey);
    const signCommits = isTrue(get(signingKeys.commitSign));
    const signTags = isTrue(get(signingKeys.tagSign));
    const program = format === 'ssh' ? get(signingKeys.sshProgram) : get(signingKeys.gpgProgram);
    const allowed = get(signingKeys.allowedSigners);

    const problems: SigningProblem[] = [];
    const wantsSigning = signCommits || signTags || signingKey !== null;
    const version = await this.#deps.gpg.version(o);
    if (!version.ok && version.error.code !== 'NotFound') return version;
    const gpgVersion = version.ok ? version.value : null;
    const gpg = { available: gpgVersion !== null, version: gpgVersion };

    if (format === 'unknown') {
      problems.push({
        code: 'unsupportedFormat',
        message: `Unsupported gpg.format "${rawFormat}".`,
      });
    }
    if (wantsSigning && signingKey === null && format !== 'x509') {
      problems.push({
        code: 'noSigningKey',
        message: 'Signing is enabled but user.signingkey is not set.',
      });
    }
    if (format === 'openpgp' && wantsSigning) {
      if (!gpg.available) {
        problems.push({
          code: 'gpgMissing',
          message: 'GnuPG was not found; commits cannot be signed.',
        });
      } else if (signingKey !== null && isHex.test(signingKey)) {
        const keys = await this.#deps.gpg.listSecretKeys(o);
        if (!keys.ok) return keys;
        if (!keys.value.some((k) => keyMatches(k, signingKey))) {
          problems.push({
            code: 'keyNotInKeyring',
            message: 'The signing key is not in the GnuPG secret keyring.',
          });
        }
      }
    }
    if (format === 'ssh' && wantsSigning) {
      if (allowed === null) {
        problems.push({
          code: 'allowedSignersNotConfigured',
          message: 'gpg.ssh.allowedSignersFile is not set; signatures cannot be verified.',
        });
      } else {
        const file = resolveConfigured(
          this.#deps.env.platform,
          allowed,
          this.#deps.env.homeDir,
          session.info.worktree ?? session.info.gitDir,
        );
        const st = await this.#deps.fs.stat(file, o);
        if (!st.ok) return st;
        if (st.value === null) {
          problems.push({
            code: 'allowedSignersFileMissing',
            message: 'The allowed signers file does not exist.',
          });
        }
      }
    }
    return ok({
      format,
      signingKey,
      signCommits,
      signTags,
      program,
      allowedSignersFile: allowed,
      gpg,
      problems,
    });
  }

  /** Secret GPG keys (`NotFound` when gpg is missing). */
  async listGpgKeys(o?: CallOptions): AsyncResult<readonly GpgKey[]> {
    return abortedErr(o?.signal) ?? this.#deps.gpg.listSecretKeys(o);
  }

  /** Generates a key after checking the spec. */
  async generateGpgKey(spec: GpgKeySpec, o?: CallOptions): AsyncResult<GpgKey> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const bad = validateSpec(spec);
    if (bad !== undefined) return bad;
    return this.#deps.gpg.generateKey(spec, o);
  }

  /** Public keys of `~/.ssh`. */
  listSshKeys(o?: CallOptions): AsyncResult<readonly SshPublicKey[]> {
    return listSshPublicKeys(this.#deps.fs, this.#deps.env, o);
  }

  /**
   * Writes the signing preset (`gpg.format`, `user.signingkey`, the program key, for SSH
   * `gpg.ssh.allowedSignersFile`, `commit.gpgsign`, `tag.gpgsign`) at `cfg.scope`.
   * Undoable through the journal when an executor is wired.
   */
  async configure(
    session: SigningSession,
    cfg: SigningConfig,
    o?: CallOptions,
  ): AsyncResult<CommandResult<void>> {
    const parsed = parseSigningConfig(cfg);
    if (!parsed.ok) return parsed;
    let config = parsed.value;
    let createdDefault: string | undefined;
    if (config.format === 'ssh' && config.allowedSignersFile === undefined) {
      const existing = await session.engine.config.get(session.info, signingKeys.allowedSigners, o);
      if (!existing.ok) return existing;
      if (existing.value === null || existing.value === '') {
        createdDefault = this.#defaultSignersFile(session, config.scope);
        config = { ...config, allowedSignersFile: createdDefault };
      }
    }
    const warnings: Warning[] = [];
    let result: CommandResult<void>;
    if (this.#deps.executor !== undefined) {
      const r = await this.#deps.executor.run(
        // The executor takes a full RepositorySession; the service type is a structural subset.
        session as RepositorySession,
        { type: 'signing.configure', params: config },
        o,
      );
      if (!r.ok) return r;
      result = {
        opId: r.value.opId,
        value: undefined,
        warnings: r.value.warnings,
        ...(r.value.journalEntryId === undefined ? {} : { journalEntryId: r.value.journalEntryId }),
      };
    } else {
      const r = await applyPreset(session.engine, session.info, config, o?.signal);
      if (!r.ok) return r;
      result = { opId: `signing-${String(++this.#directOps)}`, value: undefined, warnings: [] };
    }
    if (createdDefault !== undefined) {
      const w = await this.#ensureFile(createdDefault, o);
      if (w !== undefined) warnings.push(w);
    }
    return ok(
      warnings.length === 0 ? result : { ...result, warnings: [...result.warnings, ...warnings] },
    );
  }

  /** Verification state of a commit (the badge of F-054). */
  async verify(session: SigningSession, oid: Oid, o?: CallOptions): AsyncResult<SignatureStatus> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    if (!engineHas(session.engine, 'commit')) {
      return fail(
        'Unsupported',
        'verifyUnsupported',
        'The repository engine cannot verify signatures.',
      );
    }
    return session.engine.commit.verify(session.info, oid, o);
  }

  #defaultSignersFile(session: SigningSession, scope: 'local' | 'global'): string {
    const { env } = this.#deps;
    return scope === 'global'
      ? joinNative(env.platform, env.homeDir, '.config', 'git', 'allowed_signers')
      : joinNative(env.platform, session.info.commonDir, 'allowed_signers');
  }

  /** Creates an empty file (and its directory) when missing; a warning when that fails. */
  async #ensureFile(file: string, o?: CallOptions): Promise<Warning | undefined> {
    const { fs } = this.#deps;
    const failed = (): Warning => ({
      code: 'signing.allowedSignersNotCreated',
      message: {
        key: 'signing.allowedSignersNotCreated',
        fallback: 'The allowed signers file could not be created.',
      },
      details: { path: file },
    });
    if (await fs.exists(file, o)) return undefined;
    const m = await fs.mkdirp(parentDir(file), o);
    if (!m.ok) return failed();
    const w = await fs.writeFileAtomic(file, '', o);
    return w.ok ? undefined : failed();
  }

  async #signersFile(session: SigningSession, o?: CallOptions): Promise<Result<string>> {
    const v = await session.engine.config.get(session.info, signingKeys.allowedSigners, o);
    if (!v.ok) return v;
    if (v.value === null || v.value === '') {
      return fail(
        'PreconditionFailed',
        'allowedSignersNotConfigured',
        'gpg.ssh.allowedSignersFile is not set; configure SSH signing first.',
      );
    }
    return ok(
      resolveConfigured(
        this.#deps.env.platform,
        v.value,
        this.#deps.env.homeDir,
        session.info.worktree ?? session.info.gitDir,
      ),
    );
  }

  async #readText(file: string, o?: CallOptions): Promise<Result<string>> {
    const r = await this.#deps.fs.readText(file, o);
    if (!r.ok && r.error.code === 'NotFound') return ok('');
    return r;
  }

  async #readSigners(
    session: SigningSession,
    o?: CallOptions,
  ): AsyncResult<readonly AllowedSigner[]> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const file = await this.#signersFile(session, o);
    if (!file.ok) return file;
    const text = await this.#readText(file.value, o);
    return text.ok ? ok(parseAllowedSigners(text.value)) : text;
  }

  async #addSigner(
    session: SigningSession,
    identity: Identity,
    key: string,
    o?: CallOptions,
  ): AsyncResult<void> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const principal = validatePrincipal(identity.email);
    if (!principal.ok) return principal;
    const pub = parsePublicKey(key);
    if (!pub.ok) return pub;
    const file = await this.#signersFile(session, o);
    if (!file.ok) return file;
    const text = await this.#readText(file.value, o);
    if (!text.ok) return text;
    const next = addSigner(text.value, principal.value, pub.value);
    if (!next.added) return ok(undefined);
    const m = await this.#deps.fs.mkdirp(parentDir(file.value), o);
    if (!m.ok) return m;
    return this.#deps.fs.writeFileAtomic(file.value, next.text, o);
  }

  async #removeSigner(
    session: SigningSession,
    identity: Identity,
    o?: CallOptions,
  ): AsyncResult<void> {
    const aborted = abortedErr(o?.signal);
    if (aborted !== undefined) return aborted;
    const principal = validatePrincipal(identity.email);
    if (!principal.ok) return principal;
    const file = await this.#signersFile(session, o);
    if (!file.ok) return file;
    const text = await this.#readText(file.value, o);
    if (!text.ok) return text;
    const next = removeSigner(text.value, principal.value);
    if (next.removed === 0) return ok(undefined);
    return this.#deps.fs.writeFileAtomic(file.value, next.text, o);
  }
}

function isTrue(v: string | null): boolean {
  return v !== null && /^(?:true|yes|on|1)$/i.test(v.trim());
}

function keyMatches(k: GpgKey, wanted: string): boolean {
  const w = wanted.replace(/^0x/i, '').toUpperCase();
  return k.fingerprint.toUpperCase().endsWith(w) || k.keyId.toUpperCase().endsWith(w);
}

// eslint-disable-next-line no-control-regex -- rejecting control characters is the point
const unsafe = /[\u0000-\u001f\u007f<>]/;

function validateSpec(spec: GpgKeySpec): Result<never> | undefined {
  const name = spec.name.trim();
  const email = spec.email.trim();
  if (name === '' || unsafe.test(spec.name)) {
    return fail(
      'InvalidArgument',
      'invalidKeySpec',
      'The key name is empty or has illegal characters.',
    );
  }
  if (!/^[^\s@<>]+@[^\s@<>]+$/.test(email)) {
    return fail('InvalidArgument', 'invalidKeySpec', 'The key e-mail address is not valid.');
  }
  if (spec.comment !== undefined && unsafe.test(spec.comment)) {
    return fail('InvalidArgument', 'invalidKeySpec', 'The key comment has illegal characters.');
  }
  const d = spec.expiresInDays;
  if (d !== undefined && d !== null && (!Number.isInteger(d) || d < 1 || d > 36500)) {
    return fail('InvalidArgument', 'invalidKeySpec', 'The expiry must be 1 to 36500 days.');
  }
  return undefined;
}
