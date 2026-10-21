/**
 * Test-only pieces for the signing integration tests: the pipeline test engine extended with
 * `ConfigPort` and `CommitPort` over real git, and a `GpgPort` over the real `gpg` binary.
 * (Application tests may not import the production adapters, see ADR-0002.)
 */
import { spawnSync } from 'node:child_process';

import { parseOid, type ConfigEntry, type Oid, type SignatureStatus } from '@git-averse/domain';
import type { Repo } from '@git-averse/git-fixtures';
import { AppError, err, ok, type Result } from '@git-averse/kernel';
import type { CommitPort, ConfigPort, GitEngine, GpgKey, GpgPort } from '@git-averse/ports';

import { cliEngine } from '../../commands/__fixtures__/cli-engine.js';

const dec = new TextDecoder();

function fail(code: 'GitFailed' | 'NothingToCommit', stderr: string): Result<never> {
  return err(AppError.create({ code, message: { key: 'test.git', fallback: stderr } }));
}

export function configPort(repo: Repo): ConfigPort {
  const git = (args: readonly string[]) => repo.git(args, { expectFail: true });
  return {
    async list() {
      const r = await git(['config', '--list', '--show-origin', '--show-scope', '-z']);
      if (r.code !== 0) return fail('GitFailed', r.stderr);
      const parts = dec.decode(r.stdout).split('\0');
      const out: ConfigEntry[] = [];
      for (let i = 0; i + 2 < parts.length; i += 3) {
        const scope = parts[i] ?? '';
        const origin = parts[i + 1] ?? '';
        const kv = parts[i + 2] ?? '';
        const nl = kv.indexOf('\n');
        if (scope === '') continue;
        out.push({
          key: nl < 0 ? kv : kv.slice(0, nl),
          value: nl < 0 ? '' : kv.slice(nl + 1),
          scope: scope as ConfigEntry['scope'],
          origin,
        });
      }
      return ok(out);
    },
    async get(_repo, key) {
      const r = await git(['config', '--get', key]);
      if (r.code === 1) return ok(null);
      return r.code === 0
        ? ok(dec.decode(r.stdout).replace(/\n$/, ''))
        : fail('GitFailed', r.stderr);
    },
    async set(_repo, key, value, scope) {
      const r = await git(['config', `--${scope}`, key, value]);
      return r.code === 0 ? ok(undefined) : fail('GitFailed', r.stderr);
    },
    async unset(_repo, key, scope) {
      const r = await git(['config', `--${scope}`, '--unset-all', key]);
      return r.code === 0 || r.code === 5 ? ok(undefined) : fail('GitFailed', r.stderr);
    },
  };
}

const stateOf: Readonly<Record<string, SignatureStatus['state']>> = {
  G: 'good',
  B: 'bad',
  U: 'untrusted',
  X: 'expired',
  Y: 'expiredKey',
  R: 'revoked',
  E: 'missingKey',
  N: 'none',
};

export function commitPort(repo: Repo): CommitPort {
  const git = (args: readonly string[], stdin?: string) =>
    repo.git(args, { expectFail: true, ...(stdin === undefined ? {} : { stdin }) });
  return {
    async commit(_repo, opts) {
      const sign = opts.sign === true ? ['-S'] : opts.sign === false ? ['--no-gpg-sign'] : [];
      const r = await git(
        ['commit', ...sign, ...(opts.allowEmpty === true ? ['--allow-empty'] : []), '-F', '-'],
        opts.message,
      );
      if (r.code !== 0) return fail('GitFailed', r.stderr);
      const head = await git(['rev-parse', 'HEAD']);
      return parseOid(dec.decode(head.stdout).trim());
    },
    async verify(_repo, oid) {
      const r = await git(['log', '-1', '--format=%G?%x00%GS%x00%GK', oid]);
      if (r.code !== 0) return fail('GitFailed', r.stderr);
      const [flag, signer, key] = dec.decode(r.stdout).replace(/\n$/, '').split('\0');
      const state = stateOf[flag ?? 'N'] ?? 'none';
      return ok({
        state,
        ...(signer === undefined || signer === '' ? {} : { signer }),
        ...(key === undefined || key === '' ? {} : { key }),
      });
    },
  };
}

/** The pipeline test engine plus real config and commit ports. */
export function signingEngine(repo: Repo): GitEngine {
  return { ...cliEngine(repo), config: configPort(repo), commit: commitPort(repo) };
}

/** A `GpgPort` over the real gpg, with the keyring of the repo's isolated HOME. */
export function shellGpg(repo: Repo): GpgPort & { readonly gnupgHome: string; stop(): void } {
  const home = repo.env['HOME'] ?? '';
  const gnupgHome = `${home}/.gnupg`;
  const env = { ...repo.env, GNUPGHOME: gnupgHome };
  const gpg = (args: readonly string[]) =>
    spawnSync('gpg', ['--batch', '--no-tty', ...args], { env, encoding: 'utf8' });
  const keys = (): readonly GpgKey[] => {
    const r = gpg(['--list-secret-keys', '--with-colons']);
    if (r.status !== 0) return [];
    const out: GpgKey[] = [];
    let cur: { created: number; algo: string; fpr?: string; uid: string[] } | undefined;
    const flush = () => {
      if (cur?.fpr !== undefined) {
        out.push({
          keyId: cur.fpr.slice(-16),
          fingerprint: cur.fpr,
          userIds: cur.uid,
          algorithm: cur.algo,
          created: cur.created,
          canSign: true,
          validity: 'valid',
        });
      }
    };
    for (const line of r.stdout.split('\n')) {
      const f = line.split(':');
      if (f[0] === 'sec') {
        flush();
        cur = { created: Number(f[5]), algo: f[3] ?? '', uid: [] };
      } else if (f[0] === 'fpr' && cur !== undefined && cur.fpr === undefined) cur.fpr = f[9] ?? '';
      else if (f[0] === 'uid' && cur !== undefined) cur.uid.push(f[9] ?? '');
    }
    flush();
    return out;
  };
  return {
    gnupgHome,
    stop() {
      spawnSync('gpgconf', ['--homedir', gnupgHome, '--kill', 'all'], { env, stdio: 'ignore' });
    },
    version: () => {
      const r = gpg(['--version']);
      return Promise.resolve(ok(r.status === 0 ? (r.stdout.split('\n')[0] ?? null) : null));
    },
    listSecretKeys: () => Promise.resolve(ok(keys())),
    generateKey(spec) {
      const dir = gnupgHome;
      spawnSync('mkdir', ['-p', '-m', '700', dir]);
      const uid = `${spec.name} <${spec.email}>`;
      const r = gpg([
        '--pinentry-mode',
        'loopback',
        '--passphrase',
        '',
        '--quick-generate-key',
        uid,
        spec.algorithm ?? 'ed25519',
        'sign',
        'never',
      ]);
      const key = keys().find((k) => k.userIds.includes(uid));
      return Promise.resolve(
        r.status === 0 && key !== undefined
          ? ok(key)
          : err(AppError.create({ code: 'Io', message: { key: 'test.gpg', fallback: r.stderr } })),
      );
    },
  };
}

export type { Oid };
