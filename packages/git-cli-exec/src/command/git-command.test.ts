import { describe, expect, it } from 'vitest';

import { AppError, secret } from '@git-averse/kernel';

import { fakeInstallation, fakeRepo, unwrapErr } from '../__fixtures__/helpers.js';

import { GitCommandBuilder } from './builder.js';
import { allowedConfigKeys, isAllowedConfigKey, isAllowedConfigValue } from './config-keys.js';
import {
  filterInheritedEnv,
  isAllowlistedEnvKey,
  isNeverInherited,
  isTraceEnvKey,
  isValidEnvName,
  pinnedEnv,
  pinnedEnvFor,
} from './env.js';
import { containsSecret, redactArg, validateCommand, type GitCommand } from './git-command.js';
import {
  gitSubcommands,
  isGitSubcommand,
  subcommandRoot,
  subcommandTokens,
  supportsEndOfOptions,
  supportsPathspecFromFile,
  supportsProgress,
} from './subcommands.js';

const valid = GitCommandBuilder.for(fakeRepo(), fakeInstallation())
  .sub('status')
  .readOnly()
  .build();

function tamper(patch: Partial<GitCommand>): GitCommand {
  return { ...valid, ...patch };
}

describe('validateCommand (run-time re-validation)', () => {
  it('accepts what the builder produced', () => {
    expect(validateCommand(valid).ok).toBe(true);
  });

  it('returns the builder rejection', () => {
    const rejected = AppError.create({
      code: 'InvalidArgument',
      message: { key: 'k', fallback: 'f' },
    });
    expect(unwrapErr(validateCommand(tamper({ rejected }))).message.key).toBe('k');
  });

  it('refuses subcommands outside the allowlist or missing from argv', () => {
    expect(
      unwrapErr(validateCommand(tamper({ subcommand: 'daemon' as 'status' }))).message.key,
    ).toBe('error.gitCommand.subcommand');
    expect(
      unwrapErr(validateCommand(tamper({ args: valid.args.filter((a) => a !== 'status') }))).message
        .key,
    ).toBe('error.gitCommand.subcommandMissing');
  });

  it('refuses per-subcommand aliases of dangerous options placed after the subcommand', () => {
    const clone = GitCommandBuilder.for(null, fakeInstallation())
      .sub('clone')
      .arg('https://h/r.git')
      .arg('d')
      .build();
    expect(validateCommand(clone).ok).toBe(true);
    const at = clone.args.indexOf('clone') + 1;
    const tampered: GitCommand = {
      ...clone,
      args: [...clone.args.slice(0, at), '-c', 'core.sshCommand=evil', ...clone.args.slice(at)],
    };
    expect(unwrapErr(validateCommand(tampered)).message.key).toBe(
      'error.gitCommand.optionDangerous',
    );
    // After the positional marker "-c" is data; for other subcommands the letter is harmless.
    expect(validateCommand({ ...clone, args: [...clone.args, '-c'] }).ok).toBe(true);
    const sw = GitCommandBuilder.for(fakeRepo(), fakeInstallation())
      .sub('switch')
      .opt('-c', 'topic')
      .build();
    expect(validateCommand(sw).ok).toBe(true);
  });

  it('refuses -c keys outside the allowlist and unknown global options', () => {
    const args = ['--no-pager', '-c', 'core.sshCommand=evil', 'status'];
    expect(unwrapErr(validateCommand(tamper({ args }))).message.key).toBe(
      'error.gitCommand.configKey',
    );
    const args2 = ['--no-pager', '-c', 'novalue', 'status'];
    expect(unwrapErr(validateCommand(tamper({ args: args2 }))).message.params).toEqual({
      key: 'novalue',
    });
    const args3 = ['--git-dir=/evil', 'status'];
    expect(unwrapErr(validateCommand(tamper({ args: args3 }))).message.key).toBe(
      'error.gitCommand.globalOption',
    );
    const ok = ['--no-pager', '-c', 'diff.renames=true', '-c', 'color.ui=never', 'status'];
    expect(validateCommand(tamper({ args: ok })).ok).toBe(true);
  });

  it('refuses NUL and secrets in argv', () => {
    expect(unwrapErr(validateCommand(tamper({ args: [...valid.args, 'a\0'] }))).message.key).toBe(
      'error.gitCommand.nul',
    );
    const s = secret('tamper-secret-value');
    expect(unwrapErr(validateCommand(tamper({ args: [...valid.args, s] }))).message.key).toBe(
      'error.gitCommand.secretInArgv',
    );
  });

  it('refuses inherited GIT_* redirections and unknown variables, allows declared extras', () => {
    for (const k of [
      'GIT_DIR',
      'GIT_WORK_TREE',
      'GIT_INDEX_FILE',
      'GIT_CONFIG_GLOBAL',
      'GIT_TRACE2',
      'EDITOR',
    ]) {
      const r = validateCommand(tamper({ env: { ...valid.env, [k]: 'x' } }));
      expect(unwrapErr(r).message.key).toBe('error.gitCommand.envKey');
    }
    const extra = validateCommand(
      tamper({ env: { ...valid.env, GIT_INDEX_FILE: '/x' }, extraEnvKeys: ['GIT_INDEX_FILE'] }),
    );
    expect(extra.ok).toBe(true);
    const s = secret('env-secret-value');
    expect(
      unwrapErr(validateCommand(tamper({ env: { ...valid.env, X: s }, extraEnvKeys: ['X'] })))
        .message.key,
    ).toBe('error.gitCommand.secretInEnv');
    expect(
      unwrapErr(validateCommand(tamper({ env: { ...valid.env, 'A=B': 'x' } }))).message.key,
    ).toBe('error.gitCommand.envSyntax');
    expect(
      unwrapErr(validateCommand(tamper({ env: { ...valid.env, A: 'x\0' } }))).message.key,
    ).toBe('error.gitCommand.envSyntax');
    // Windows spellings of allowlisted names are accepted.
    expect(validateCommand(tamper({ env: { Path: 'C:\\x', SYSTEMROOT: 'C:\\Windows' } })).ok).toBe(
      true,
    );
  });
});

describe('subcommand allowlist', () => {
  it('accepts roots and family actions, nothing else', () => {
    for (const s of gitSubcommands) expect(isGitSubcommand(s)).toBe(true);
    for (const s of [
      'stash push',
      'worktree add',
      'submodule update',
      'commit-graph write',
      'maintenance run',
      'notes list',
      'remote add',
      'sparse-checkout set',
    ]) {
      expect(isGitSubcommand(s)).toBe(true);
    }
    for (const s of [
      'daemon',
      'upload-pack',
      'receive-pack',
      'filter-branch',
      'stash nope',
      'status x',
      'stash push x',
      'Status',
      ' status',
      'help',
    ]) {
      expect(isGitSubcommand(s)).toBe(false);
    }
  });

  it('splits tokens and roots', () => {
    expect(subcommandTokens('stash push')).toEqual(['stash', 'push']);
    expect(subcommandRoot('worktree add')).toBe('worktree');
    expect(subcommandRoot('log')).toBe('log');
  });

  it('knows end-of-options, progress and pathspec-from-file support', () => {
    expect(supportsEndOfOptions('log')).toBe(true);
    expect(supportsEndOfOptions('checkout')).toBe(false);
    expect(supportsEndOfOptions('stash push')).toBe(false);
    expect(supportsEndOfOptions('stash apply')).toBe(true);
    expect(supportsEndOfOptions('archive')).toBe(false);
    expect(supportsEndOfOptions('submodule status')).toBe(false);
    expect(supportsEndOfOptions('worktree add')).toBe(true);
    expect(supportsProgress('fetch')).toBe(true);
    expect(supportsProgress('commit')).toBe(false);
    expect(supportsPathspecFromFile('add')).toBe(true);
    expect(supportsPathspecFromFile('log')).toBe(false);
  });
});

describe('config allowlist', () => {
  it('contains no program-running key', () => {
    const lower = allowedConfigKeys.map((k) => k.toLowerCase());
    for (const k of [
      'core.sshcommand',
      'core.pager',
      'core.editor',
      'core.hookspath',
      'diff.external',
      'credential.helper',
      'gpg.program',
      'core.gitproxy',
      'core.askpass',
    ]) {
      expect(lower).not.toContain(k);
    }
    expect(lower.some((k) => k.startsWith('filter.') || k.endsWith('.textconv'))).toBe(false);
  });

  it('is case-insensitive and restricts core.fsmonitor to booleans', () => {
    expect(isAllowedConfigKey('Diff.Renames')).toBe(true);
    expect(isAllowedConfigKey('core.pager')).toBe(false);
    expect(isAllowedConfigValue('core.fsmonitor', 'TRUE')).toBe(true);
    expect(isAllowedConfigValue('core.fsmonitor', '.git/hooks/x')).toBe(false);
    expect(isAllowedConfigValue('user.name', 'anything at all')).toBe(true);
  });
});

describe('environment helpers', () => {
  it('allowlist, proxies and never-inherited names', () => {
    expect(isAllowlistedEnvKey('PATH')).toBe(true);
    expect(isAllowlistedEnvKey('Path')).toBe(false);
    expect(isAllowlistedEnvKey('Path', 'win32')).toBe(true);
    expect(isAllowlistedEnvKey('HTTPS_PROXY')).toBe(true);
    expect(isAllowlistedEnvKey('all_proxy')).toBe(true);
    expect(isAllowlistedEnvKey('my_proxy')).toBe(false);
    expect(isAllowlistedEnvKey('GIT_DIR')).toBe(false);
    expect(isNeverInherited('GIT_CONFIG_NOSYSTEM')).toBe(true);
    expect(isNeverInherited('git_trace', 'win32')).toBe(true);
    expect(isNeverInherited('git_trace', 'linux')).toBe(false);
    expect(isNeverInherited('GIT_SSH_COMMAND')).toBe(false);
    expect(isAllowlistedEnvKey('GIT_SSH_COMMAND')).toBe(true);
  });

  it('passes the signing, SSH, askpass, display and TLS variables (ADR-0002 amendment)', () => {
    for (const k of [
      'GNUPGHOME',
      'GIT_SSH',
      'GIT_SSH_COMMAND',
      'GIT_SSH_VARIANT',
      'SSH_AUTH_SOCK',
      'SSH_ASKPASS',
      'GIT_ASKPASS',
      'DISPLAY',
      'WAYLAND_DISPLAY',
      'XDG_RUNTIME_DIR',
      'GIT_SSL_CAINFO',
      'SSL_CERT_FILE',
      'NO_PROXY',
      'no_proxy',
      'HTTPS_PROXY',
    ]) {
      expect(isAllowlistedEnvKey(k), k).toBe(true);
    }
    expect(isAllowlistedEnvKey('gnupghome')).toBe(false);
    expect(isAllowlistedEnvKey('gnupghome', 'win32')).toBe(true);
    for (const k of ['GIT_SSL_NO_VERIFY', 'GIT_PROXY_COMMAND', 'GIT_EDITOR', 'GITHUB_TOKEN']) {
      expect(isAllowlistedEnvKey(k), k).toBe(false);
    }
  });

  it('GIT_TRACE* is inherited only with the opt-in, and never GIT_TRACE_REDACT', () => {
    const vars = {
      GIT_TRACE: '/tmp/t',
      GIT_TRACE2_EVENT: '/tmp/e',
      GIT_TRACE_CURL: '1',
      GIT_TRACE_REDACT: '0',
      PATH: '/bin',
    };
    expect(filterInheritedEnv(vars)).toEqual({ PATH: '/bin' });
    expect(filterInheritedEnv(vars, 'linux', { inheritTrace: false })).toEqual({ PATH: '/bin' });
    expect(filterInheritedEnv(vars, 'linux', { inheritTrace: true })).toEqual({
      GIT_TRACE: '/tmp/t',
      GIT_TRACE2_EVENT: '/tmp/e',
      GIT_TRACE_CURL: '1',
      PATH: '/bin',
    });
    expect(
      filterInheritedEnv({ git_trace_redact: '0', git_trace: '1' }, 'win32', {
        inheritTrace: true,
      }),
    ).toEqual({ git_trace: '1' });
    expect(isTraceEnvKey('GIT_TRACE_PACKET')).toBe(true);
    expect(isTraceEnvKey('GIT_TRACER')).toBe(true);
    expect(isTraceEnvKey('XGIT_TRACE')).toBe(false);
    // The opt-in never opens the other never-inherited names.
    expect(isAllowlistedEnvKey('GIT_DIR', 'linux', { inheritTrace: true })).toBe(false);
    expect(isAllowlistedEnvKey('GIT_CONFIG_GLOBAL', 'linux', { inheritTrace: true })).toBe(false);
  });

  it('pinnedEnvFor combines hardening, read-only and trace variables', () => {
    expect(pinnedEnvFor(false)).toEqual(pinnedEnv);
    expect(pinnedEnvFor(true)).toEqual({ ...pinnedEnv, GIT_OPTIONAL_LOCKS: '0' });
    expect(pinnedEnvFor(false, { inheritTrace: true })).toEqual({
      ...pinnedEnv,
      GIT_TRACE_REDACT: '1',
    });
    expect(Object.isFrozen(pinnedEnvFor(true))).toBe(true);
  });

  it('filterInheritedEnv keeps spelling and freezes', () => {
    const out = filterInheritedEnv({ Path: 'x', HOME: 'h', FOO: 'f' }, 'win32');
    expect(out).toEqual({ Path: 'x', HOME: 'h' });
    expect(Object.isFrozen(out)).toBe(true);
    expect(filterInheritedEnv({})).toEqual({});
  });

  it('validates env names', () => {
    expect(isValidEnvName('A_B')).toBe(true);
    expect(isValidEnvName('')).toBe(false);
    expect(isValidEnvName('A=B')).toBe(false);
    expect(isValidEnvName('A\0')).toBe(false);
  });
});

describe('secret helpers', () => {
  it('detects registered secrets and URL credentials', () => {
    const s = secret('helper-secret-xyz');
    expect(containsSecret(`--x=${s}`)).toBe(true);
    expect(containsSecret('https://u:p@host/r.git')).toBe(true);
    expect(containsSecret('plain text')).toBe(false);
    expect(redactArg(`a ${s}`)).toBe('a [REDACTED]');
  });
});

describe('environment of built commands (ADR-0002 amendment 2026-10-21)', () => {
  const inherited = {
    PATH: '/usr/bin',
    HOME: '/home/u',
    GNUPGHOME: '/home/u/.gnupg-work',
    GIT_SSH_COMMAND: 'ssh -o IdentitiesOnly=yes',
    GIT_ASKPASS: '/usr/lib/ssh/x11-ssh-askpass',
    GIT_TRACE: '/tmp/trace.log',
    GIT_TRACE_REDACT: '0',
    LC_ALL: 'de_DE.UTF-8',
    GIT_TERMINAL_PROMPT: '1',
    SECRET_TOKEN: 'fake-token-not-real',
  };
  const build = (
    opts: { readonly trace?: boolean; readonly extra?: Readonly<Record<string, string>> } = {},
  ): GitCommand => {
    const inst = {
      ...fakeInstallation({
        env: filterInheritedEnv(inherited, 'linux', { inheritTrace: opts.trace === true }),
      }),
      ...(opts.trace === true ? { envPolicy: { inheritTrace: true } } : {}),
    };
    return GitCommandBuilder.for(fakeRepo(), inst)
      .sub('fetch')
      .env(opts.extra ?? {})
      .build();
  };

  it('passes signing and SSH variables, forces the pinned ones, drops the rest', () => {
    const cmd = build();
    expect(cmd.rejected).toBeUndefined();
    expect(cmd.env).toEqual({
      PATH: '/usr/bin',
      HOME: '/home/u',
      GNUPGHOME: '/home/u/.gnupg-work',
      GIT_SSH_COMMAND: 'ssh -o IdentitiesOnly=yes',
      GIT_ASKPASS: '/usr/lib/ssh/x11-ssh-askpass',
      ...pinnedEnv,
    });
    expect(cmd.inheritTrace).toBeUndefined();
    expect(validateCommand(cmd).ok).toBe(true);
  });

  it('an explicit askpass extra replaces the inherited one', () => {
    const cmd = build({ extra: { GIT_ASKPASS: '/opt/git-averse/askpass' } });
    expect(cmd.env['GIT_ASKPASS']).toBe('/opt/git-averse/askpass');
    expect(validateCommand(cmd).ok).toBe(true);
  });

  it('with the trace opt-in, GIT_TRACE* is inherited and GIT_TRACE_REDACT=1 is pinned', () => {
    const cmd = build({ trace: true });
    expect(cmd.env['GIT_TRACE']).toBe('/tmp/trace.log');
    expect(cmd.env['GIT_TRACE_REDACT']).toBe('1');
    expect(cmd.inheritTrace).toBe(true);
    expect(validateCommand(cmd).ok).toBe(true);
    expect(build({ trace: true, extra: { GIT_TRACE_REDACT: '0' } }).rejected?.message.key).toBe(
      'error.gitCommand.envPinned',
    );
    expect(build({ extra: { GIT_TRACE_REDACT: '0' } }).rejected?.message.key).toBe(
      'error.gitCommand.envPinned',
    );
  });

  it('validateCommand refuses trace variables without the opt-in and unredacted traces', () => {
    const plain = build();
    const traced = build({ trace: true });
    const smuggled = { ...plain, env: { ...plain.env, GIT_TRACE_CURL: '1' } };
    expect(unwrapErr(validateCommand(smuggled)).message.key).toBe('error.gitCommand.envKey');
    const unredacted = { ...traced, env: { ...traced.env, GIT_TRACE_REDACT: '0' } };
    expect(unwrapErr(validateCommand(unredacted)).message.key).toBe('error.gitCommand.traceRedact');
    const notListed = { ...plain, env: { ...plain.env, SECRET_TOKEN: 'fake-token-not-real' } };
    expect(unwrapErr(validateCommand(notListed)).message.key).toBe('error.gitCommand.envKey');
  });
});
