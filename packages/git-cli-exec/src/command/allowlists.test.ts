/**
 * Security review gate: the allowlists that decide what reaches a git child are pinned here, so
 * any change to them shows up in review as a test change. Also checks every user-facing message
 * the command layer produces (keys, fallbacks, placeholders).
 */
import { readFileSync } from 'node:fs';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

import { describe, expect, it } from 'vitest';

import type { RefName, Revspec } from '@git-averse/domain';
import { AppError, secret, type Message } from '@git-averse/kernel';
import { verifyGolden } from '@git-averse/testing';

import { fakeInstallation, fakeRepo } from '../__fixtures__/helpers.js';

import { GitCommandBuilder, pathspecArgvBudget } from './builder.js';
import { allowedConfigKeys, pinnedConfig, type AllowedConfigKey } from './config-keys.js';
import {
  inheritedEnvAllowlist,
  isAllowlistedEnvKey,
  isNeverInherited,
  neverInherited,
  pinnedEnv,
  readOnlyEnv,
  traceEnv,
} from './env.js';
import { validateCommand, type GitCommand } from './git-command.js';
import {
  gitSubcommands,
  isGitSubcommand,
  supportsEndOfOptions,
  supportsPathspecFromFile,
  supportsProgress,
  type GitSubcommand,
} from './subcommands.js';

const here = dirname(fileURLToPath(import.meta.url));

describe('allowlists (pinned for review)', () => {
  it('subcommand roots', () => {
    expect([...gitSubcommands]).toEqual([
      'add',
      'apply',
      'archive',
      'blame',
      'branch',
      'cat-file',
      'check-attr',
      'check-ignore',
      'check-ref-format',
      'checkout',
      'cherry-pick',
      'clean',
      'clone',
      'commit',
      'commit-graph',
      'commit-tree',
      'config',
      'count-objects',
      'describe',
      'diff',
      'diff-files',
      'diff-index',
      'diff-tree',
      'fetch',
      'for-each-ref',
      'format-patch',
      'fsck',
      'gc',
      'hash-object',
      'init',
      'interpret-trailers',
      'log',
      'ls-files',
      'ls-remote',
      'ls-tree',
      'maintenance',
      'merge',
      'merge-base',
      'merge-tree',
      'mktag',
      'mktree',
      'mv',
      'name-rev',
      'notes',
      'pack-refs',
      'prune',
      'pull',
      'push',
      'read-tree',
      'rebase',
      'reflog',
      'remote',
      'repack',
      'reset',
      'restore',
      'rev-list',
      'rev-parse',
      'revert',
      'rm',
      'shortlog',
      'show',
      'show-ref',
      'sparse-checkout',
      'stash',
      'status',
      'submodule',
      'switch',
      'symbolic-ref',
      'tag',
      'update-index',
      'update-ref',
      'var',
      'verify-commit',
      'verify-tag',
      'version',
      'worktree',
      'write-tree',
    ]);
  });

  it('family actions', () => {
    const families: Record<string, readonly string[]> = {
      stash: ['push', 'list', 'show', 'apply', 'pop', 'drop', 'store', 'create', 'branch', 'clear'],
      worktree: ['add', 'list', 'lock', 'unlock', 'move', 'remove', 'prune', 'repair'],
      submodule: [
        'add',
        'status',
        'init',
        'deinit',
        'update',
        'sync',
        'set-branch',
        'set-url',
        'absorbgitdirs',
      ],
      'commit-graph': ['write', 'verify'],
      maintenance: ['run'],
      notes: ['list', 'show', 'add', 'remove'],
      remote: ['add', 'remove', 'rename', 'set-url', 'get-url', 'show', 'prune'],
      'sparse-checkout': ['list', 'init', 'set', 'add', 'disable', 'reapply'],
    };
    const everyAction = [...new Set(Object.values(families).flat()), 'foreach', 'frobnicate', ''];
    for (const root of gitSubcommands) {
      for (const action of everyAction) {
        expect(isGitSubcommand(`${root} ${action}`), `${root} ${action}`).toBe(
          families[root]?.includes(action) === true,
        );
      }
    }
    expect(isGitSubcommand('stash push now')).toBe(false);
  });

  it('per-subcommand capabilities', () => {
    const all: GitSubcommand[] = [
      ...gitSubcommands,
      'stash push',
      'stash apply',
      'commit-graph write',
      'maintenance run',
      'worktree add',
      'submodule update',
    ];
    expect(all.filter((s) => !supportsEndOfOptions(s))).toEqual([
      'archive',
      'blame',
      'check-attr',
      'check-ref-format',
      'checkout',
      'reset',
      'restore',
      'stash',
      'submodule',
      'update-index',
      'var',
      'stash push',
      'submodule update',
    ]);
    expect(all.filter((s) => supportsProgress(s))).toEqual([
      'checkout',
      'clone',
      'fetch',
      'gc',
      'pull',
      'push',
      'repack',
      'switch',
      'commit-graph write',
      'maintenance run',
      'worktree add',
      'submodule update',
    ]);
    expect(all.filter((s) => supportsPathspecFromFile(s))).toEqual([
      'add',
      'checkout',
      'commit',
      'reset',
      'restore',
      'rm',
      'stash push',
    ]);
  });

  it('-c keys and pinned configuration', () => {
    expect([...allowedConfigKeys]).toEqual([
      'advice.detachedHead',
      'advice.statusHints',
      'advice.commitBeforeMerge',
      'advice.resolveConflict',
      'advice.skippedCherryPicks',
      'commit.gpgSign',
      'commitGraph.readChangedPaths',
      'commitGraph.changedPathsVersion',
      'core.abbrev',
      'core.autocrlf',
      'core.commentChar',
      'core.commitGraph',
      'core.fsmonitor',
      'core.longpaths',
      'core.precomposeUnicode',
      'core.safecrlf',
      'core.splitIndex',
      'core.untrackedCache',
      'diff.algorithm',
      'diff.ignoreSubmodules',
      'diff.mnemonicPrefix',
      'diff.noprefix',
      'diff.relative',
      'diff.renameLimit',
      'diff.renames',
      'fetch.writeCommitGraph',
      'gc.auto',
      'gc.writeCommitGraph',
      'gpg.format',
      'i18n.commitEncoding',
      'init.defaultBranch',
      'log.decorate',
      'log.mailmap',
      'log.showSignature',
      'maintenance.auto',
      'merge.conflictStyle',
      'merge.renames',
      'pack.useBitmaps',
      'protocol.file.allow',
      'pull.rebase',
      'rebase.autoStash',
      'rerere.enabled',
      'status.relativePaths',
      'status.renames',
      'status.showUntrackedFiles',
      'status.submoduleSummary',
      'submodule.recurse',
      'tag.gpgSign',
      'user.email',
      'user.name',
      'user.signingKey',
    ]);
    expect(pinnedConfig).toEqual([
      ['core.quotepath', 'false'],
      ['color.ui', 'never'],
      ['i18n.logOutputEncoding', 'UTF-8'],
    ]);
    const b = GitCommandBuilder.for(fakeRepo(), fakeInstallation()).sub('status');
    for (const value of ['true', 'false', 'yes', 'no', 'on', 'off', '1', '0', 'TRUE']) {
      expect(b.config('core.fsmonitor', value).build().rejected, value).toBeUndefined();
    }
    for (const value of ['', '2', 'hook.sh', 'truex']) {
      expect(b.config('core.fsmonitor', value).build().rejected, value).toBeDefined();
    }
  });

  it('environment lists', () => {
    expect([...inheritedEnvAllowlist]).toEqual([
      'PATH',
      'HOME',
      'USERPROFILE',
      'APPDATA',
      'LOCALAPPDATA',
      'SystemRoot',
      'TEMP',
      'TMP',
      'TMPDIR',
      'LANG',
      'XDG_CONFIG_HOME',
      'XDG_RUNTIME_DIR',
      'GNUPGHOME',
      'SSH_AUTH_SOCK',
      'GIT_SSH',
      'GIT_SSH_COMMAND',
      'GIT_SSH_VARIANT',
      'SSH_ASKPASS',
      'SSH_ASKPASS_REQUIRE',
      'GIT_ASKPASS',
      'DISPLAY',
      'WAYLAND_DISPLAY',
      'XAUTHORITY',
      'DBUS_SESSION_BUS_ADDRESS',
      'GIT_SSL_CAINFO',
      'GIT_SSL_CAPATH',
      'SSL_CERT_FILE',
      'SSL_CERT_DIR',
    ]);
    expect([...neverInherited]).toEqual([
      'GIT_DIR',
      'GIT_WORK_TREE',
      'GIT_INDEX_FILE',
      'GIT_CONFIG*',
      'GIT_EXEC_PATH',
      'GIT_TRACE*',
      'GIT_ALTERNATE_OBJECT_DIRECTORIES',
      'GIT_OBJECT_DIRECTORY',
      'GIT_NAMESPACE',
      'GIT_COMMON_DIR',
      'GIT_CEILING_DIRECTORIES',
    ]);
    expect(pinnedEnv).toEqual({ GIT_TERMINAL_PROMPT: '0', LC_ALL: 'C', GIT_FLUSH: '1' });
    expect(readOnlyEnv).toEqual({ GIT_OPTIONAL_LOCKS: '0' });
    expect(traceEnv).toEqual({ GIT_TRACE_REDACT: '1' });
    // Never inherited, not even by accident: TLS verification off, config redirection.
    for (const k of ['GIT_SSL_NO_VERIFY', 'GIT_CONFIG_GLOBAL', 'GIT_EXEC_PATH', 'EDITOR']) {
      expect(isAllowlistedEnvKey(k), k).toBe(false);
    }
    // Exact names match exactly; starred names by prefix.
    expect(isNeverInherited('GIT_DIRX')).toBe(false);
    expect(isNeverInherited('GIT_CONFIGX')).toBe(true);
    expect(isNeverInherited('GIT_TRACE')).toBe(true);
    expect(isNeverInherited('XGIT_TRACE')).toBe(false);
    expect(isAllowlistedEnvKey('xhttp_proxy')).toBe(false);
    expect(isAllowlistedEnvKey('http_proxyx')).toBe(false);
    expect(isAllowlistedEnvKey('FTP_PROXY')).toBe(true);
    expect(isAllowlistedEnvKey('SystemRoot', 'win32')).toBe(true);
    expect(isAllowlistedEnvKey('SYSTEMROOT', 'win32')).toBe(true);
    expect(isAllowlistedEnvKey('SYSTEMROOT', 'linux')).toBe(false);
    expect(isAllowlistedEnvKey('GIT_DIR', 'win32')).toBe(false);
  });
});

function checkMessage(m: Message, where: string): void {
  expect(m.key, where).toMatch(/^error\.[a-zA-Z]+\.[a-zA-Z]+$/);
  expect(m.fallback.trim().length, where).toBeGreaterThan(5);
  for (const [, name] of m.fallback.matchAll(/\{(\w+)\}/g)) {
    expect(m.params?.[name ?? ''], `${where}: {${String(name)}}`).toBeDefined();
  }
}

describe('command-layer messages', () => {
  const b = (): GitCommandBuilder => GitCommandBuilder.for(fakeRepo(), fakeInstallation());
  const s = secret('message-test-secret');
  const builders: readonly GitCommandBuilder[] = [
    b(),
    b().sub('status').sub('log'),
    b().sub('nope' as 'status'),
    b()
      .sub('log')
      .flag('x' as '-x'),
    b()
      .sub('log')
      .flag(7 as unknown as '-x'),
    b().sub('log').flag('-a\u0001'),
    b().sub('log').flag('--end-of-options'),
    b().sub('log').flag('--exec=x'),
    b()
      .sub('log')
      .flag(`--x=${s}` as '-x'),
    b().sub('log').opt('--a=b', 'c'),
    b()
      .sub('log')
      .opt('--a', 3 as unknown as string),
    b().sub('log').opt('--a', 'b\0'),
    b()
      .sub('log')
      .config('core.pager' as AllowedConfigKey, 'x'),
    b()
      .sub('log')
      .config(undefined as unknown as AllowedConfigKey, 'x'),
    b().sub('log').config('user.name', 'a\u0007'),
    b().sub('status').config('core.fsmonitor', 'x'),
    b()
      .sub('log')
      .rev('-x' as Revspec),
    b()
      .sub('branch')
      .ref('-x' as RefName),
    b().sub('config').arg(''),
    b().sub('checkout').arg('-x'),
    b()
      .sub('add')
      .pathspecs([{ path: '' }]),
    b()
      .sub('add')
      .pathspecs([{ path: 'x', magic: 'nope' as 'glob' }]),
    b()
      .sub('add')
      .pathspecs([{ path: s }]),
    b()
      .sub('add')
      .pathspecs([{ path: 'a\0' }]),
    b().sub('log').env({ '': 'x' }),
    b().sub('log').env({ LC_ALL: 'x' }),
    b()
      .sub('log')
      .env({ A: 1 as unknown as string }),
    b().sub('log').env({ A: s }),
    b().sub('log').cwd(''),
    b().sub('log').timeout(-1),
    b().sub('log').expectExit(-1),
    b()
      .sub('log')
      .cancellable('x' as 'kill'),
    b().sub('status').progress(),
    b().sub('cat-file').interactiveStdin().stdin('x'),
  ];
  const valid = b().sub('status').build();
  const tampered: GitCommand[] = [
    { ...valid, subcommand: 'nope' as 'status' },
    { ...valid, args: ['--no-pager'] },
    { ...valid, args: ['-c', 'core.pager=x', 'status'] },
    { ...valid, args: ['--git-dir=x', 'status'] },
    { ...valid, args: ['status', 'a\0'] },
    { ...valid, args: ['status', s] },
    { ...valid, env: { 'A=': 'x' } },
    { ...valid, env: { EDITOR: 'x' } },
    { ...valid, env: { X: s }, extraEnvKeys: ['X'] },
    { ...valid, inheritTrace: true },
  ];

  it('every rejection carries a complete, translatable message', () => {
    const keys = new Set<string>();
    const catalog: Record<string, unknown> = {};
    for (const builder of builders) {
      const e = builder.build().rejected;
      if (e === undefined) throw new Error('expected a rejection');
      expect(AppError.is(e)).toBe(true);
      expect(e.code).toBe('InvalidArgument');
      checkMessage(e.message, e.message.key);
      keys.add(e.message.key);
      catalog[`builder ${String(Object.keys(catalog).length).padStart(2, '0')}`] = e.message;
    }
    for (const cmd of tampered) {
      const r = validateCommand(cmd);
      if (r.ok) throw new Error('expected a rejection');
      checkMessage(r.error.message, r.error.message.key);
      keys.add(r.error.message.key);
      catalog[`validate ${String(Object.keys(catalog).length).padStart(2, '0')}`] = r.error.message;
    }
    // Every invalidCommand key used in the sources is produced by at least one case above.
    const used = new Set<string>();
    for (const file of ['builder.ts', 'git-command.ts']) {
      const src = readFileSync(join(here, file), 'utf8');
      for (const [, key] of src.matchAll(/invalidCommand\(\s*'(\w+)'/g))
        used.add(`error.gitCommand.${String(key)}`);
    }
    expect([...used].filter((k) => !keys.has(k))).toEqual([]);
    verifyGolden('messages', catalog, { dir: join(here, '__golden__'), gitVersion: '2.43.0' });
    expect(keys.has('error.revspec.dash')).toBe(true);
  });

  it('keeps pathspecs in argv up to the budget and moves them to stdin beyond', () => {
    const half = Math.floor(pathspecArgvBudget / 2);
    const fits = b()
      .sub('add')
      .pathspecs([
        { path: 'a'.repeat(half - 1) },
        { path: 'b'.repeat(pathspecArgvBudget - half - 1) },
      ])
      .build();
    expect(fits.args).toContain('--');
    const over = b()
      .sub('add')
      .pathspecs([{ path: 'a'.repeat(half) }, { path: 'b'.repeat(pathspecArgvBudget - half) }])
      .build();
    expect(over.args).toContain('--pathspec-from-file=-');
  });

  it('accepts the boundary values of exit codes and argument shapes', () => {
    expect(b().sub('diff').expectExit(0, 255).build().expectedExit).toEqual([0, 255]);
    expect(b().sub('log').opt('-n', '').build().args.slice(-2)).toEqual(['-n', '']);
    expect(b().sub('log').flag('-z').build().rejected).toBeUndefined();
    expect(b().sub('log').flag('--a=b').build().args.slice(-1)).toEqual(['--a=b']);
    expect(b().sub('log').timeout(Number.POSITIVE_INFINITY).build().timeoutMs).toBe(
      Number.POSITIVE_INFINITY,
    );
    // The subcommand may come first (no global options) for hand-built commands.
    expect(validateCommand({ ...valid, args: ['status', '--porcelain'] }).ok).toBe(true);
    expect(validateCommand({ ...valid, args: ['-c'], subcommand: 'status' }).ok).toBe(false);
    expect(
      validateCommand({ ...valid, subcommand: 'stash push', args: ['stash', 'push'] }).ok,
    ).toBe(true);
    expect(validateCommand({ ...valid, subcommand: 'stash push', args: ['stash'] }).ok).toBe(false);
    expect(
      validateCommand({ ...valid, subcommand: 'stash push', args: ['push', 'stash'] }).ok,
    ).toBe(false);
  });
});
