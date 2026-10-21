/**
 * An isolated git environment whose only credential helper is a fake `sh` script keeping its
 * records in a text file. Never touches the user's global git config, keychain or helpers.
 */
import { chmod, mkdir, mkdtemp, readFile, realpath, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

import { hasTool, makeIsolatedGitEnv, type IsolatedGitEnv } from '@git-averse/git-fixtures';
import { FakeEnv } from '@git-averse/testing';

export const hasGit = hasTool('git');
export const hasSh = process.platform !== 'win32';

const HELPER = String.raw`#!/bin/sh
dir=$(dirname "$0")
db="$dir/creds.db"
log="$dir/calls.log"
op="$1"
proto=; host=; user=; pass=; path=
while IFS= read -r line; do
  [ -z "$line" ] && break
  case "$line" in
    protocol=*) proto=\${line#protocol=};;
    host=*) host=\${line#host=};;
    username=*) user=\${line#username=};;
    password=*) pass=\${line#password=};;
    path=*) path=\${line#path=};;
  esac
done
printf '%s|argc=%s|%s|%s|%s|%s|%s\n' "$op" "$#" "$proto" "$host" "$path" "$user" "$([ -n "$pass" ] && echo pw || echo nopw)" >> "$log"
touch "$db"
case "$op" in
  get)
    awk -F '\t' -v p="$proto" -v h="$host" -v u="$user" '$1==p && $2==h && (u=="" || $3==u) {line=$0} END { if (line != "") { split(line, f, "\t"); print "username=" f[3]; print "password=" f[4] } }' "$db"
    ;;
  store)
    tmp="$db.tmp"
    awk -F '\t' -v p="$proto" -v h="$host" -v u="$user" '!($1==p && $2==h && $3==u)' "$db" > "$tmp"
    printf '%s\t%s\t%s\t%s\n' "$proto" "$host" "$user" "$pass" >> "$tmp"
    mv "$tmp" "$db"
    ;;
  erase)
    tmp="$db.tmp"
    awk -F '\t' -v p="$proto" -v h="$host" -v u="$user" '!($1==p && $2==h && (u=="" || $3==u))' "$db" > "$tmp"
    mv "$tmp" "$db"
    ;;
esac
exit 0
`.replaceAll('\\${', '${');

export interface CredentialHome {
  readonly git: IsolatedGitEnv;
  /** Complete child environment for `git credential`. */
  readonly vars: Readonly<Record<string, string>>;
  readonly env: FakeEnv;
  /**
   * Explicit extras for `GitCredentialStoreOptions.env`. The store never inherits `GIT_CONFIG*`
   * (ADR-0002 allowlist), so the isolation variables (no system config, the temporary global
   * config) must be passed explicitly or git would read the machine's /etc/gitconfig helpers.
   */
  readonly extras: Readonly<Record<string, string>>;
  readonly helperDir: string;
  /** Lines of the fake helper's call log: `op|argc=N|proto|host|path|user|pw`. */
  calls(): Promise<string[]>;
  /** The helper's records (`proto<TAB>host<TAB>user<TAB>password`). */
  records(): Promise<string[]>;
  dispose(): Promise<void>;
}

/** Creates the environment; `helper: 'none'` configures no helper at all. */
export async function makeCredentialHome(
  opts: { readonly helper?: 'fake' | 'failing' | 'none' } = {},
): Promise<CredentialHome> {
  const git = await makeIsolatedGitEnv();
  const helperDir = await realpath(await mkdtemp(join(tmpdir(), 'cred-helper-')));
  await mkdir(helperDir, { recursive: true });
  const script = join(helperDir, 'helper.sh');
  const kind = opts.helper ?? 'fake';
  if (kind !== 'none') {
    await writeFile(
      script,
      kind === 'failing' ? '#!/bin/sh\necho "helper exploded" >&2\nexit 7\n' : HELPER,
    );
    await chmod(script, 0o755);
    const configPath = join(git.home, '.gitconfig');
    const current = await readFile(configPath, 'utf8');
    await writeFile(configPath, `${current}[credential]\n\thelper = ${script}\n`);
  }
  const vars = { ...git.env };
  const env = new FakeEnv({ vars, homeDir: git.home });
  const extras: Record<string, string> = {};
  for (const k of ['GIT_CONFIG_GLOBAL', 'GIT_CONFIG_NOSYSTEM', 'GIT_ATTR_NOSYSTEM']) {
    const v = vars[k];
    if (v !== undefined) extras[k] = v;
  }
  const read = async (name: string): Promise<string[]> => {
    try {
      return (await readFile(join(helperDir, name), 'utf8')).split('\n').filter((l) => l !== '');
    } catch {
      return [];
    }
  };
  return {
    git,
    vars,
    env,
    extras,
    helperDir,
    calls: () => read('calls.log'),
    records: () => read('creds.db'),
    dispose: async () => {
      await git.dispose();
      await rm(helperDir, { recursive: true, force: true });
    },
  };
}
