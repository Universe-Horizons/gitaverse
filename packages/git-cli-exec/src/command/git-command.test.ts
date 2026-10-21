import { describe, expect, it } from 'vitest';

import { AppError, secret } from '@git-averse/kernel';

import { fakeInstallation, fakeRepo, unwrapErr } from '../__fixtures__/helpers.js';

import { GitCommandBuilder } from './builder.js';
import { allowedConfigKeys, isAllowedConfigKey, isAllowedConfigValue } from './config-keys.js';
import {
  filterInheritedEnv,
  isAllowlistedEnvKey,
  isNeverInherited,
  isValidEnvName,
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
    expect(isAllowlistedEnvKey('GIT_SSH_COMMAND')).toBe(false);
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
