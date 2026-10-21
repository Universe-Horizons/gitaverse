import { describe, expect, it } from 'vitest';

import { unsafeRefName, unsafeRevspec, type Revspec, type RefName } from '@git-averse/domain';
import { secret } from '@git-averse/kernel';

import { argvPrefix, dec, fakeInstallation, fakeRepo, unwrapErr } from '../__fixtures__/helpers.js';

import { GitCommandBuilder, defaultGitTimeoutMs, pathspecArgvBudget } from './builder.js';
import type { AllowedConfigKey } from './config-keys.js';
import { validateCommand } from './git-command.js';
import type { GitSubcommand } from './subcommands.js';

const inst = fakeInstallation();
const repo = fakeRepo();
const b = (): GitCommandBuilder => GitCommandBuilder.for(repo, inst);
const literal = [...argvPrefix, '--literal-pathspecs'];

function rejection(builder: GitCommandBuilder): string {
  const cmd = builder.build();
  expect(cmd.rejected?.code).toBe('InvalidArgument');
  return cmd.rejected?.message.key ?? '';
}

describe('GitCommandBuilder argv', () => {
  it('always starts with the hardening prefix and --literal-pathspecs', () => {
    expect(b().sub('status').build().args).toEqual([...literal, 'status']);
  });

  it('flag() appends options after the subcommand in call order', () => {
    const cmd = b().sub('status').flag('--porcelain=v2').flag('-z').build();
    expect(cmd.args).toEqual([...literal, 'status', '--porcelain=v2', '-z']);
  });

  it('opt() renders long options as --name=value and short ones as two tokens', () => {
    const cmd = b().sub('log').opt('--format', '%H%x00').opt('-n', '5').build();
    expect(cmd.args).toEqual([...literal, 'log', '--format=%H%x00', '-n', '5']);
  });

  it('opt() binds a value that starts with "-" to its option', () => {
    const cmd = b().sub('log').opt('--grep', '-fix').build();
    expect(cmd.args.slice(-1)).toEqual(['--grep=-fix']);
    expect(cmd.rejected).toBeUndefined();
  });

  it('config() inserts allowlisted -c overrides before the subcommand', () => {
    const cmd = b().sub('diff').config('diff.renameLimit', '1000').flag('-M').build();
    expect(cmd.args).toEqual([...literal, '-c', 'diff.renameLimit=1000', 'diff', '-M']);
  });

  it('rev() places revisions after --end-of-options', () => {
    const cmd = b().sub('log').rev(unsafeRevspec('main~2')).rev(unsafeRevspec('^v1.0')).build();
    expect(cmd.args).toEqual([...literal, 'log', '--end-of-options', 'main~2', '^v1.0']);
  });

  it('ref() places reference names after --end-of-options', () => {
    const cmd = b()
      .sub('update-ref')
      .ref(unsafeRefName('refs/heads/topic'))
      .rev(unsafeRevspec('0123456789abcdef0123456789abcdef01234567'))
      .build();
    expect(cmd.args).toEqual([
      ...literal,
      'update-ref',
      '--end-of-options',
      'refs/heads/topic',
      '0123456789abcdef0123456789abcdef01234567',
    ]);
  });

  it('options added after revisions still precede --end-of-options', () => {
    const cmd = b()
      .sub('log')
      .rev(unsafeRevspec('HEAD'))
      .flag('-z')
      .opt('--max-count', '3')
      .build();
    expect(cmd.args).toEqual([
      ...literal,
      'log',
      '-z',
      '--max-count=3',
      '--end-of-options',
      'HEAD',
    ]);
  });

  it('arg() adds positional values (which may start with "-" after the marker)', () => {
    const cmd = b().sub('config').flag('--get').arg('core.bare').build();
    expect(cmd.args).toEqual([...literal, 'config', '--get', '--end-of-options', 'core.bare']);
    const dash = b().sub('worktree add').arg('-weird dir').build();
    expect(dash.args.slice(-2)).toEqual(['--end-of-options', '-weird dir']);
  });

  it('pathspecs() always follow --, literally by default', () => {
    const cmd = b()
      .sub('log')
      .rev(unsafeRevspec('HEAD'))
      .pathspecs([{ path: 'src/a b.ts' }, { path: '-starts-with-dash' }, { path: ':(glob)*' }])
      .build();
    expect(cmd.args).toEqual([
      ...literal,
      'log',
      '--end-of-options',
      'HEAD',
      '--',
      'src/a b.ts',
      '-starts-with-dash',
      ':(glob)*',
    ]);
  });

  it('pathspecs() with magic drop --literal-pathspecs and spell every magic explicitly', () => {
    const cmd = b()
      .sub('ls-files')
      .pathspecs([
        { path: '*.ts', magic: 'glob' },
        { path: 'vendor', magic: 'exclude' },
        { path: 'x' },
      ])
      .build();
    expect(cmd.args).toEqual([
      ...argvPrefix,
      'ls-files',
      '--',
      ':(glob)*.ts',
      ':(exclude)vendor',
      ':(literal)x',
    ]);
  });

  it('pathspecs with explicit literal magic keep literal mode', () => {
    const cmd = b()
      .sub('add')
      .pathspecs([{ path: 'a', magic: 'literal' }])
      .build();
    expect(cmd.args).toEqual([...literal, 'add', '--', 'a']);
  });

  it('pathspecs([]) emits a bare -- and repeated calls append', () => {
    expect(b().sub('log').rev(unsafeRevspec('main')).pathspecs([]).build().args.slice(-1)).toEqual([
      '--',
    ]);
    const cmd = b()
      .sub('add')
      .pathspecs([{ path: 'a' }])
      .pathspecs([{ path: 'b' }])
      .build();
    expect(cmd.args.slice(-3)).toEqual(['--', 'a', 'b']);
  });

  it('keeps unicode, spaces, CRLF and Windows-looking paths verbatim', () => {
    const paths = ['dïr/ファイル.txt', 'with space/x', 'crlf\r\nname', 'C:\\Users\\me\\file.txt'];
    const cmd = b()
      .sub('add')
      .pathspecs(paths.map((path) => ({ path })))
      .build();
    expect(cmd.rejected).toBeUndefined();
    expect(cmd.args.slice(-paths.length)).toEqual(paths);
  });

  it('moves huge pathspec lists to stdin for commands that support --pathspec-from-file', () => {
    const many = Array.from({ length: 2000 }, (_, i) => ({
      path: `dir/file-${String(i).padStart(5, '0')}.txt`,
    }));
    const cmd = b().sub('add').pathspecs(many).build();
    expect(cmd.args).toEqual([...literal, 'add', '--pathspec-from-file=-', '--pathspec-file-nul']);
    expect(dec(cmd.stdin ?? new Uint8Array()).split('\0')).toEqual(many.map((p) => p.path));
    expect(many.reduce((n, p) => n + p.path.length + 1, 0)).toBeGreaterThan(pathspecArgvBudget);
  });

  it('keeps huge pathspec lists in argv when the command cannot read them from stdin', () => {
    const many = Array.from({ length: 2000 }, (_, i) => ({
      path: `dir/file-${String(i).padStart(5, '0')}.txt`,
    }));
    const cmd = b().sub('log').pathspecs(many).build();
    expect(cmd.args.indexOf('--')).toBe(literal.length + 1);
    expect(cmd.stdin).toBeUndefined();
    const withStdin = b().sub('add').stdin('x').pathspecs(many).build();
    expect(withStdin.args).toContain('--');
  });

  it('family subcommands become two tokens', () => {
    expect(b().sub('stash push').flag('--include-untracked').build().args).toEqual([
      ...literal,
      'stash',
      'push',
      '--include-untracked',
    ]);
    expect(b().sub('worktree list').flag('--porcelain').flag('-z').build().args.slice(-4)).toEqual([
      'worktree',
      'list',
      '--porcelain',
      '-z',
    ]);
  });

  it('omits --end-of-options for subcommands that misread it', () => {
    const checkout = b().sub('checkout').rev(unsafeRevspec('main')).build();
    expect(checkout.args).toEqual([...literal, 'checkout', 'main']);
    const reset = b().sub('reset').flag('--hard').rev(unsafeRevspec('HEAD~1')).build();
    expect(reset.args).toEqual([...literal, 'reset', '--hard', 'HEAD~1']);
    const restore = b()
      .sub('restore')
      .opt('--source', 'HEAD')
      .pathspecs([{ path: 'f' }])
      .build();
    expect(restore.args).toEqual([...literal, 'restore', '--source=HEAD', '--', 'f']);
    // archive treats "--" as a path once --end-of-options was seen; check-attr, var and the
    // submodule family reject the marker outright (git 2.43).
    const archive = b()
      .sub('archive')
      .rev(unsafeRevspec('HEAD'))
      .pathspecs([{ path: 'src' }])
      .build();
    expect(archive.args).toEqual([...literal, 'archive', 'HEAD', '--', 'src']);
    for (const sub of ['check-attr', 'var', 'submodule status', 'update-index'] as const) {
      const cmd = b().sub(sub).arg('x').build();
      expect(cmd.rejected).toBeUndefined();
      expect(cmd.args).not.toContain('--end-of-options');
      expect(rejection(b().sub(sub).arg('-x'))).toBe('error.gitCommand.argDash');
    }
  });

  it('progress() adds --progress after the options and lifts the default timeout', () => {
    const cmd = b().sub('gc').flag('--prune=now').progress().build();
    expect(cmd.args).toEqual([...literal, 'gc', '--prune=now', '--progress']);
    expect(cmd.timeoutMs).toBe(Number.POSITIVE_INFINITY);
    expect(cmd.progress).toBe(true);
  });
});

describe('GitCommandBuilder environment', () => {
  const inherited = {
    PATH: '/usr/bin',
    HOME: '/home/u',
    LANG: 'de_DE.UTF-8',
    SSH_AUTH_SOCK: '/tmp/agent',
    https_proxy: 'http://proxy:3128',
    NO_PROXY: 'localhost',
    XDG_CONFIG_HOME: '/home/u/.config',
    GIT_DIR: '/evil/.git',
    GIT_WORK_TREE: '/evil',
    GIT_INDEX_FILE: '/evil/index',
    GIT_CONFIG_GLOBAL: '/evil/config',
    GIT_CONFIG_PARAMETERS: "'core.pager'='evil'",
    GIT_CONFIG_COUNT: '1',
    GIT_TRACE: '1',
    GIT_TRACE2_EVENT: '/tmp/t',
    GIT_EXEC_PATH: '/evil/libexec',
    GIT_ALTERNATE_OBJECT_DIRECTORIES: '/evil/objects',
    GIT_NAMESPACE: 'ns',
    EDITOR: 'vim',
    SECRET_TOKEN: 'abc',
    NODE_OPTIONS: '--inspect',
  };
  const envInst = fakeInstallation({ env: inherited });

  it('is the allowlist of inherited variables plus the pinned ones', () => {
    const cmd = GitCommandBuilder.for(repo, envInst).sub('status').build();
    expect(cmd.env).toEqual({
      PATH: '/usr/bin',
      HOME: '/home/u',
      LANG: 'de_DE.UTF-8',
      SSH_AUTH_SOCK: '/tmp/agent',
      https_proxy: 'http://proxy:3128',
      NO_PROXY: 'localhost',
      XDG_CONFIG_HOME: '/home/u/.config',
      GIT_TERMINAL_PROMPT: '0',
      LC_ALL: 'C',
      GIT_FLUSH: '1',
    });
  });

  it('never inherits repository-redirecting GIT_* variables', () => {
    const cmd = GitCommandBuilder.for(repo, envInst).sub('status').build();
    for (const k of Object.keys(cmd.env)) {
      expect(k).not.toMatch(
        /^GIT_(DIR|WORK_TREE|INDEX_FILE|CONFIG|TRACE|EXEC_PATH|ALTERNATE|NAMESPACE)/,
      );
    }
  });

  it('readOnly() adds GIT_OPTIONAL_LOCKS=0 and marks the command kill-cancellable', () => {
    const cmd = GitCommandBuilder.for(repo, envInst).sub('status').readOnly().build();
    expect(cmd.env['GIT_OPTIONAL_LOCKS']).toBe('0');
    expect(cmd.readOnly).toBe(true);
    expect(cmd.cancellable).toBe('kill');
    const write = GitCommandBuilder.for(repo, envInst).sub('commit').build();
    expect(write.env['GIT_OPTIONAL_LOCKS']).toBeUndefined();
    expect(write.cancellable).toBe('queued-only');
  });

  it('explicit extras are passed even when they are never inherited', () => {
    const cmd = b().sub('add').env({ GIT_INDEX_FILE: '/tmp/backup-index', CUSTOM: 'x' }).build();
    expect(cmd.env['GIT_INDEX_FILE']).toBe('/tmp/backup-index');
    expect(cmd.env['CUSTOM']).toBe('x');
    expect(cmd.extraEnvKeys).toEqual(['GIT_INDEX_FILE', 'CUSTOM']);
    expect(validateCommand(cmd).ok).toBe(true);
  });

  it('matches Windows variable names case-insensitively', () => {
    const win = fakeInstallation({
      platform: 'win32',
      executable: 'C:\\Program Files\\Git\\cmd\\git.exe',
      env: {
        Path: 'C:\\Windows',
        SYSTEMROOT: 'C:\\Windows',
        UserProfile: 'C:\\Users\\me',
        git_dir: 'x',
        ComSpec: 'cmd',
      },
    });
    const cmd = GitCommandBuilder.for(null, win).sub('version').build();
    expect(cmd.env).toMatchObject({
      Path: 'C:\\Windows',
      SYSTEMROOT: 'C:\\Windows',
      UserProfile: 'C:\\Users\\me',
    });
    expect(cmd.env['git_dir']).toBeUndefined();
    expect(cmd.env['ComSpec']).toBeUndefined();
    expect(cmd.executable).toBe('C:\\Program Files\\Git\\cmd\\git.exe');
    expect(validateCommand(cmd).ok).toBe(true);
  });

  it('on Windows, pinned names are protected and extras replace inherited spellings case-insensitively', () => {
    const win = fakeInstallation({
      platform: 'win32',
      env: { Path: 'C:\\W', Home: 'C:\\U', TEMP: 'C:\\T' },
    });
    const w = (): GitCommandBuilder => GitCommandBuilder.for(null, win).sub('version');
    expect(rejection(w().env({ lc_all: 'de' }))).toBe('error.gitCommand.envPinned');
    expect(rejection(w().env({ git_optional_locks: '1' }))).toBe('error.gitCommand.envPinned');
    const cmd = w().env({ PATH: 'D:\\override', temp: 'D:\\T' }).build();
    expect(cmd.env).toEqual({
      Home: 'C:\\U',
      PATH: 'D:\\override',
      temp: 'D:\\T',
      GIT_TERMINAL_PROMPT: '0',
      LC_ALL: 'C',
      GIT_FLUSH: '1',
    });
    expect(validateCommand(cmd).ok).toBe(true);
    // On POSIX names are case-sensitive: lc_all is another variable and PATH stays inherited.
    const posix = b().sub('log').env({ lc_all: 'de', path: '/x' }).build();
    expect(posix.rejected).toBeUndefined();
    expect(posix.env).toMatchObject({
      lc_all: 'de',
      LC_ALL: 'C',
      path: '/x',
      PATH: '/usr/bin:/bin',
    });
  });

  it('drops inherited values containing NUL', () => {
    const cmd = GitCommandBuilder.for(repo, fakeInstallation({ env: { PATH: 'a\0b', HOME: '/h' } }))
      .sub('status')
      .build();
    expect(cmd.env['PATH']).toBeUndefined();
    expect(cmd.env['HOME']).toBe('/h');
  });
});

describe('GitCommandBuilder other fields', () => {
  it('defaults cwd to the worktree, the git dir of a bare repository, or nothing', () => {
    expect(b().sub('status').build().cwd).toBe('/repo');
    expect(
      GitCommandBuilder.for(fakeRepo({ bare: true }), inst)
        .sub('log')
        .build().cwd,
    ).toBe('/repo.git');
    expect(GitCommandBuilder.for(null, inst).sub('version').build().cwd).toBeUndefined();
    expect(b().sub('status').cwd('/elsewhere').build().cwd).toBe('/elsewhere');
  });

  it('records repoId, executable, version and subcommand', () => {
    const cmd = b().sub('status').build();
    expect(cmd).toMatchObject({
      executable: '/usr/bin/git',
      repoId: 'repo-1',
      gitVersion: '2.43.0',
      subcommand: 'status',
      interactiveStdin: false,
    });
    expect(GitCommandBuilder.for(null, inst).sub('version').build().repoId).toBeUndefined();
  });

  it('has a default timeout, overridable', () => {
    expect(b().sub('status').build().timeoutMs).toBe(defaultGitTimeoutMs);
    expect(b().sub('status').timeout(5).build().timeoutMs).toBe(5);
    expect(b().sub('gc').progress().timeout(1000).build().timeoutMs).toBe(1000);
  });

  it('expectExit() replaces the default [0] (deduplicated)', () => {
    expect(b().sub('diff').build().expectedExit).toEqual([0]);
    expect(b().sub('diff').expectExit(0, 1, 1).build().expectedExit).toEqual([0, 1]);
  });

  it('stdin() encodes strings and Secrets as UTF-8 and copies byte arrays', () => {
    expect(dec(b().sub('commit').stdin('héllo\n').build().stdin ?? new Uint8Array())).toBe(
      'héllo\n',
    );
    const s = secret('hunter2-stdin-only');
    const cmd = b().sub('commit').stdin(s).build();
    expect(dec(cmd.stdin ?? new Uint8Array())).toBe('hunter2-stdin-only');
    expect(cmd.args.join(' ')).not.toContain('hunter2');
    const bytes = new Uint8Array([1, 2, 3]);
    const c2 = b().sub('hash-object').stdin(bytes).build();
    bytes[0] = 9;
    expect([...(c2.stdin ?? [])]).toEqual([1, 2, 3]);
  });

  it('cancellable() and interactiveStdin() override the defaults', () => {
    const cmd = b().sub('fetch').cancellable('kill').build();
    expect(cmd.cancellable).toBe('kill');
    const coop = b().sub('status').readOnly().cancellable('cooperative').build();
    expect(coop.cancellable).toBe('cooperative');
    expect(
      b().sub('cat-file').flag('--batch-command').interactiveStdin().build().interactiveStdin,
    ).toBe(true);
  });

  it('redactedArgv is git plus the argv', () => {
    const cmd = b().sub('status').build();
    expect(cmd.redactedArgv).toEqual(['git', ...cmd.args]);
  });

  it('is immutable: extending a shared builder never changes it', () => {
    const base = b().sub('log');
    const one = base.flag('-z').build();
    const two = base.opt('--format', '%H').build();
    expect(one.args).toContain('-z');
    expect(two.args).not.toContain('-z');
    expect(base.build().args).toEqual([...literal, 'log']);
    expect(Object.isFrozen(one)).toBe(true);
    expect(Object.isFrozen(one.args)).toBe(true);
    expect(Object.isFrozen(one.env)).toBe(true);
  });

  it('tryBuild() returns Ok for a valid command and Err for a rejected one', () => {
    expect(b().sub('status').tryBuild().ok).toBe(true);
    expect(unwrapErr(b().tryBuild()).code).toBe('InvalidArgument');
  });
});

describe('GitCommandBuilder rejections', () => {
  it('requires exactly one allowlisted subcommand', () => {
    expect(rejection(b())).toBe('error.gitCommand.subcommandMissing');
    expect(rejection(b().sub('status').sub('log'))).toBe('error.gitCommand.subcommandTwice');
    // Run-time check for values that bypassed the type system.
    for (const bad of [
      'daemon',
      'upload-pack',
      'stash frobnicate',
      'stash  push',
      '',
      'credential fill',
    ]) {
      expect(rejection(b().sub(bad as GitSubcommand))).toBe('error.gitCommand.subcommand');
    }
    expect(rejection(b().sub(42 as unknown as GitSubcommand))).toBe('error.gitCommand.subcommand');
  });

  it('refuses malformed, managed and dangerous options', () => {
    expect(
      rejection(
        b()
          .sub('log')
          .flag('x' as `-${string}`),
      ),
    ).toBe('error.gitCommand.optionSyntax');
    expect(rejection(b().sub('log').flag('-'))).toBe('error.gitCommand.optionSyntax');
    expect(rejection(b().sub('log').flag('--'))).toBe('error.gitCommand.optionSyntax');
    expect(rejection(b().sub('log').flag('--end-of-options'))).toBe(
      'error.gitCommand.optionManaged',
    );
    expect(rejection(b().sub('log').flag('--literal-pathspecs'))).toBe(
      'error.gitCommand.optionManaged',
    );
    expect(rejection(b().sub('add').flag('--pathspec-from-file=x'))).toBe(
      'error.gitCommand.optionManaged',
    );
    expect(rejection(b().sub('gc').flag('--progress'))).toBe('error.gitCommand.optionManaged');
    expect(rejection(b().sub('fetch').flag('--upload-pack=evil'))).toBe(
      'error.gitCommand.optionDangerous',
    );
    expect(rejection(b().sub('push').opt('--receive-pack', 'x'))).toBe(
      'error.gitCommand.optionDangerous',
    );
    expect(rejection(b().sub('clone').opt('--config', 'core.sshCommand=x'))).toBe(
      'error.gitCommand.optionDangerous',
    );
    expect(rejection(b().sub('clone').opt('--template', '/x'))).toBe(
      'error.gitCommand.optionDangerous',
    );
    expect(rejection(b().sub('log').flag('--git-dir=/x'))).toBe('error.gitCommand.optionDangerous');
    expect(rejection(b().sub('log').flag('-z\n'))).toBe('error.gitCommand.optionControl');
    expect(rejection(b().sub('log').opt('--format=', 'x'))).toBe('error.gitCommand.optionName');
    expect(rejection(b().sub('log').opt('--grep', 'a\0b'))).toBe('error.gitCommand.nul');
  });

  it('refuses per-subcommand aliases of dangerous options, whatever the call order', () => {
    expect(
      rejection(b().sub('clone').opt('-c', 'core.sshCommand=evil').arg('https://h/r').arg('d')),
    ).toBe('error.gitCommand.optionDangerous');
    expect(rejection(b().sub('clone').opt('-u', '/evil/upload-pack'))).toBe(
      'error.gitCommand.optionDangerous',
    );
    expect(rejection(b().sub('rebase').opt('-x', 'evil'))).toBe('error.gitCommand.optionDangerous');
    expect(rejection(b().opt('-x', 'evil').sub('rebase'))).toBe('error.gitCommand.optionDangerous');
    expect(rejection(b().sub('rebase').flag('-x=evil'))).toBe('error.gitCommand.optionDangerous');
    // The same letters are fine where they do not run programs.
    expect(b().sub('switch').opt('-c', 'topic').build().rejected).toBeUndefined();
    expect(b().sub('commit').opt('-c', 'HEAD').build().rejected).toBeUndefined();
    expect(b().sub('add').flag('-u').build().rejected).toBeUndefined();
    expect(b().sub('rebase').flag('-i').build().rejected).toBeUndefined();
  });

  it('refuses secrets and credentials anywhere in argv', () => {
    const s = secret('s3cr3t-token-value');
    const sneaky = s as string;
    expect(rejection(b().sub('log').opt('--grep', sneaky))).toBe('error.gitCommand.secretInArgv');
    expect(
      rejection(
        b()
          .sub('log')
          .flag(`--grep=${sneaky}` as `-${string}`),
      ),
    ).toBe('error.gitCommand.secretInArgv');
    expect(rejection(b().sub('config').arg(sneaky))).toBe('error.gitCommand.secretInArgv');
    expect(
      rejection(
        b()
          .sub('log')
          .rev(sneaky as Revspec),
      ),
    ).toBe('error.gitCommand.secretInArgv');
    expect(rejection(b().sub('log').config('user.name', sneaky))).toBe(
      'error.gitCommand.secretInArgv',
    );
    expect(rejection(b().sub('fetch').arg('https://user:pw@example.com/r.git'))).toBe(
      'error.gitCommand.secretInArgv',
    );
    expect(
      rejection(
        b()
          .sub('log')
          .env({ X: `token ${sneaky}` }),
      ),
    ).toBe('error.gitCommand.secretInEnv');
  });

  it('refuses -c keys outside the allowlist and program-running values', () => {
    for (const key of [
      'core.sshCommand',
      'core.pager',
      'core.editor',
      'diff.external',
      'core.hooksPath',
      'credential.helper',
      'core.quotepath',
    ]) {
      expect(
        rejection(
          b()
            .sub('log')
            .config(key as AllowedConfigKey, 'x'),
        ),
      ).toBe('error.gitCommand.configKey');
    }
    expect(rejection(b().sub('status').config('core.fsmonitor', '/tmp/hook.sh'))).toBe(
      'error.gitCommand.configValue',
    );
    expect(b().sub('status').config('core.fsmonitor', 'true').build().rejected).toBeUndefined();
    expect(rejection(b().sub('log').config('user.name', 'a\nb'))).toBe(
      'error.gitCommand.configControl',
    );
    // Keys are case-insensitive in git.
    expect(
      b()
        .sub('log')
        .config('DIFF.RENAMES' as AllowedConfigKey, 'true')
        .build().rejected,
    ).toBeUndefined();
  });

  it('refuses invalid revisions and reference names at run time', () => {
    expect(
      rejection(
        b()
          .sub('log')
          .rev('-n' as Revspec),
      ),
    ).toBe('error.revspec.dash');
    expect(
      rejection(
        b()
          .sub('log')
          .rev('' as Revspec),
      ),
    ).toBe('error.revspec.empty');
    expect(
      rejection(
        b()
          .sub('log')
          .rev('a\nb' as Revspec),
      ),
    ).toBe('error.revspec.control');
    expect(
      rejection(
        b()
          .sub('log')
          .rev(undefined as unknown as Revspec),
      ),
    ).toBe('error.revspec.empty');
    expect(
      b()
        .sub('branch')
        .ref('-x' as RefName)
        .build().rejected,
    ).toBeDefined();
    expect(
      b()
        .sub('branch')
        .ref('refs/heads/a..b' as RefName)
        .build().rejected,
    ).toBeDefined();
    expect(
      b()
        .sub('branch')
        .ref(undefined as unknown as RefName)
        .build().rejected,
    ).toBeDefined();
  });

  it('refuses empty or dash-led positional values where the marker is unavailable', () => {
    expect(rejection(b().sub('config').arg(''))).toBe('error.gitCommand.argEmpty');
    expect(rejection(b().sub('checkout').arg('-b'))).toBe('error.gitCommand.argDash');
    expect(rejection(b().sub('stash push').arg('--all'))).toBe('error.gitCommand.argDash');
  });

  it('refuses bad pathspecs', () => {
    expect(
      rejection(
        b()
          .sub('add')
          .pathspecs([{ path: '' }]),
      ),
    ).toBe('error.gitCommand.pathspecEmpty');
    expect(
      rejection(
        b()
          .sub('add')
          .pathspecs([{ path: 'a\0b' }]),
      ),
    ).toBe('error.gitCommand.nul');
    expect(
      rejection(
        b()
          .sub('add')
          .pathspecs([{ path: 'a', magic: 'attr' as 'glob' }]),
      ),
    ).toBe('error.gitCommand.pathspecMagic');
  });

  it('refuses invalid env, cwd, timeout, exit codes and modes', () => {
    expect(rejection(b().sub('log').env({ '': 'x' }))).toBe('error.gitCommand.envName');
    expect(rejection(b().sub('log').env({ 'A=B': 'x' }))).toBe('error.gitCommand.envName');
    expect(rejection(b().sub('log').env({ A: 'x\0' }))).toBe('error.gitCommand.envValue');
    expect(rejection(b().sub('log').env({ LC_ALL: 'de_DE' }))).toBe('error.gitCommand.envPinned');
    expect(rejection(b().sub('log').env({ GIT_OPTIONAL_LOCKS: '1' }))).toBe(
      'error.gitCommand.envPinned',
    );
    expect(rejection(b().sub('log').cwd(''))).toBe('error.gitCommand.cwd');
    expect(rejection(b().sub('log').cwd('a\0'))).toBe('error.gitCommand.cwd');
    expect(rejection(b().sub('log').timeout(0))).toBe('error.gitCommand.timeout');
    expect(rejection(b().sub('log').timeout(Number.NaN))).toBe('error.gitCommand.timeout');
    expect(rejection(b().sub('log').expectExit())).toBe('error.gitCommand.expectExit');
    expect(rejection(b().sub('log').expectExit(256))).toBe('error.gitCommand.expectExit');
    expect(rejection(b().sub('log').expectExit(1.5))).toBe('error.gitCommand.expectExit');
    expect(
      rejection(
        b()
          .sub('log')
          .cancellable('never' as 'kill'),
      ),
    ).toBe('error.gitCommand.cancellable');
    expect(rejection(b().sub('status').progress())).toBe('error.gitCommand.progress');
    expect(rejection(b().sub('cat-file').interactiveStdin().stdin('x'))).toBe(
      'error.gitCommand.stdinTwice',
    );
  });

  it('keeps the first problem', () => {
    const cmd = b()
      .sub('log')
      .flag('--')
      .config('core.pager' as AllowedConfigKey, 'x')
      .build();
    expect(cmd.rejected?.message.key).toBe('error.gitCommand.optionSyntax');
  });
});
