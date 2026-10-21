/**
 * Test-only `GpgPort` over the real `gpg` binary for the signing integration tests, with the
 * keyring in the fixture repository's isolated HOME. (The git side of those tests runs on the
 * real git engine, `realGitEngineFactory` of `@git-averse/application-testing`.)
 */
import { spawnSync } from 'node:child_process';

import type { Repo } from '@git-averse/git-fixtures';
import { AppError, err, ok } from '@git-averse/kernel';
import type { GpgKey, GpgPort } from '@git-averse/ports';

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
