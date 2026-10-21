/**
 * Host checks reported by `app.doctor` and the `doctor` command: the git installation and its
 * capabilities, the scheduler defaults, the watcher backend, the platform and the app data
 * directory.
 */
import type { DoctorCheck } from '@git-averse/api';
import type { GitInstallation } from '@git-averse/git-cli-exec';
import { ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { EnvPort, FileSystemPort, FileWatcherPort } from '@git-averse/ports';

import type { CoreLimits } from './config.js';

/** What the checks read. */
export interface DoctorInputs {
  readonly installation: GitInstallation;
  readonly limits: CoreLimits;
  readonly watcher: Pick<FileWatcherPort, 'backend'>;
  readonly env: EnvPort;
  readonly fs: Pick<FileSystemPort, 'stat'>;
  readonly appDataDir: string;
}

/** Runs the host checks. A failing check is reported (`ok: false`), never an Err. */
export async function doctorChecks(
  d: DoctorInputs,
  o?: CallOptions,
): AsyncResult<readonly DoctorCheck[]> {
  const caps = d.installation.capabilities;
  const checks: DoctorCheck[] = [
    {
      id: 'git',
      ok: true,
      message: {
        key: 'doctor.git',
        fallback: 'git {version} at {executable}',
        params: { version: d.installation.version.raw, executable: d.installation.executable },
      },
      details: {
        executable: d.installation.executable,
        version: d.installation.version.raw,
        capabilities: {
          aheadBehindFormat: caps.aheadBehindFormat,
          reftable: caps.reftable,
          fsmonitorBuiltin: caps.fsmonitorBuiltin,
          sparseCone: caps.sparseCone,
        },
      },
    },
    {
      id: 'scheduler',
      ok: true,
      message: {
        key: 'doctor.scheduler',
        fallback:
          'up to {maxConcurrent} git processes at once ({reserved} reserved for interactive work)',
        params: {
          maxConcurrent: d.limits.maxConcurrentGit,
          reserved: d.limits.reservedInteractive,
        },
      },
      details: {
        maxConcurrent: d.limits.maxConcurrentGit,
        reservedInteractive: d.limits.reservedInteractive,
        perRepoMax: d.limits.perRepoMax,
        maxCatFileProcesses: d.limits.maxCatFileProcesses,
        cacheBytes: d.limits.cacheBytes,
      },
    },
    {
      id: 'watcher',
      ok: d.watcher.backend !== 'none',
      message: {
        key: 'doctor.watcher',
        fallback: 'file watcher backend: {backend}',
        params: { backend: d.watcher.backend },
      },
      details: { backend: d.watcher.backend },
    },
    {
      id: 'platform',
      ok: true,
      message: {
        key: 'doctor.platform',
        fallback: '{platform}, {cpus} CPUs',
        params: { platform: d.env.platform, cpus: d.env.cpuCount },
      },
      details: { platform: d.env.platform, cpuCount: d.env.cpuCount },
    },
  ];
  const stat = await d.fs.stat(d.appDataDir, o);
  const exists = stat.ok && stat.value !== null;
  checks.push({
    id: 'appData',
    // A missing directory is created on first write; only an unreadable path is a problem.
    ok: stat.ok && (stat.value === null || stat.value.kind === 'directory'),
    message: {
      key: 'doctor.appData',
      fallback: 'app data directory {path}{state}',
      params: { path: d.appDataDir, state: exists ? '' : ' (created on first use)' },
    },
    details: { path: d.appDataDir, exists },
  });
  return ok(checks);
}
