/**
 * Round 2 wiring of `createCore` (lead integration): the remote (0.3), rewrite (0.4), hosting
 * (0.5), productivity (0.6) and maintenance (1.0) stacks over the core's command pipeline, plus
 * the method groups that serve them (`api-remote`, `api-rewrite`, `api-hosting`,
 * `api-productivity`).
 *
 * One instance of each engine serves every repository: the remote engine (M-25) with the askpass
 * bridge, the rewrite engine (M-29, one `cat-file` pool per repository it touches) and the blame
 * port (M-41, cached). Their handlers are registered on the core's `CommandRegistry`, so every
 * command they run is journaled by the same `UndoJournal` as the local commands.
 */
import { randomBytes } from 'node:crypto';
import { join } from 'node:path';

import { GitCredentialStore } from '@git-averse/adapter-credentials';
import { azureProvider } from '@git-averse/adapter-hosting-azure';
import { bitbucketCloudProvider } from '@git-averse/adapter-hosting-bitbucket-cloud';
import { bitbucketDcProvider } from '@git-averse/adapter-hosting-bitbucket-dc';
import { giteaProvider } from '@git-averse/adapter-hosting-gitea';
import { githubProvider } from '@git-averse/adapter-hosting-github';
import { gitlabProvider } from '@git-averse/adapter-hosting-gitlab';
import { NodePty, selectShell } from '@git-averse/adapter-pty';
import type { MethodGroup } from '@git-averse/api';
import { hostingMethods } from '@git-averse/api-hosting';
import { productivityMethods } from '@git-averse/api-productivity';
import { remoteMethods } from '@git-averse/api-remote';
import { rewriteMethods } from '@git-averse/api-rewrite';
import {
  AuthorIndex,
  NotificationService,
  ProfileService,
  SearchIndex,
  SettingsService,
  TerminalService,
  WorkingFileService,
  branchProvider,
  commandProvider,
  createIntegrationServices,
  createMaintenanceServices,
  createRemoteServices,
  createRewriteHandlers,
  createRewriteServices,
  createWorkspaceServices,
  fileProvider,
  registerWorkingFileHandlers,
  remotePortRefFetcher,
  repoProvider,
  tagProvider,
  type AppStateService,
  type CommandExecutor,
  type CommandRegistry,
  type CredentialStorePort,
  type IntegrationServices,
  type LoopbackListenerPort,
  type MaintenanceServices,
  type OAuthClientSource,
  type ProviderFactory,
  type RefsService,
  type RemoteServices,
  type RepositoryRegistry,
  type RewriteServices,
  type TerminalPtyPort,
  type TerminalShellSpec,
  type UndoJournal,
  type WorkspaceServices,
  type LocalServices,
} from '@git-averse/application';
import type { RepositoryInfo } from '@git-averse/domain';
import {
  AskpassBridge,
  createGitCliBlame,
  createGitCliRemoteEngine,
  createGitCliRewriteEngine,
  type GitCliBlame,
  type RewriteEngine,
} from '@git-averse/git-cli-engine';
import { CatFileBatchPool, type GitInstallation, type GitRunner } from '@git-averse/git-cli-exec';
import { ok, type Logger } from '@git-averse/kernel';
import type {
  ClockPort,
  DocumentStorePort,
  EnvPort,
  FileSystemPort,
  HttpClientPort,
  ProcessSpawnerPort,
} from '@git-averse/ports';

import type { CoreLimits } from './config.js';

/** Every hosting provider the core ships (GitHub, GitLab, Bitbucket Cloud and DC, Azure, Gitea). */
export const defaultHostingProviders: readonly ProviderFactory[] = [
  githubProvider,
  gitlabProvider,
  bitbucketCloudProvider,
  bitbucketDcProvider,
  azureProvider,
  giteaProvider,
];

/** Options of the Round 2 features (`CoreOptions.features`). All optional. */
export interface FeatureOptions {
  /** Hosting providers (default {@link defaultHostingProviders}). */
  readonly hostingProviders?: readonly ProviderFactory[];
  /** OAuth applications per provider and host (default none: token sign-in only). */
  readonly oauthClients?: OAuthClientSource;
  /** OAuth redirect listener on 127.0.0.1 (default none: the device flow only). */
  readonly loopback?: LoopbackListenerPort;
  /** How long a credential prompt waits for the client (default 2 minutes). */
  readonly credentialTimeoutMs?: number;
  /** Network watchdog in ms (engine default 120 000). */
  readonly stallTimeoutMs?: number;
  /** The shell of the integrated terminal (default: from the environment, `selectShell`). */
  readonly shell?: TerminalShellSpec;
}

/** Test seams of the Round 2 features (`CorePortOverrides`). */
export interface FeatureOverrides {
  /**
   * Where git credentials and hosting tokens are stored (default: `GitCredentialStore`, the
   * user's git credential helpers).
   */
  readonly credentialStore?: CredentialStorePort;
  /** Pseudo-terminals (default: `NodePty`, node-pty). */
  readonly pty?: TerminalPtyPort;
  /** Randomness of OAuth flows (default `node:crypto`). */
  readonly random?: { bytes(length: number): Uint8Array };
}

/** The productivity services (served by `api-productivity`). */
export interface ProductivityStack {
  readonly blame: GitCliBlame;
  readonly search: SearchIndex;
  readonly authors: AuthorIndex;
  readonly settings: SettingsService;
  readonly profiles: ProfileService;
  readonly notifications: NotificationService;
  readonly workspaces: WorkspaceServices;
  readonly files: WorkingFileService;
  readonly terminal: TerminalService;
}

/** Everything the Round 2 features add to the core (`CoreDeps.features`). */
export interface CoreFeatures {
  readonly remote: RemoteServices;
  readonly rewrite: RewriteServices;
  readonly integrations: IntegrationServices;
  readonly productivity: ProductivityStack;
  readonly maintenance: MaintenanceServices;
  /** The credential store shared by git credentials and hosting tokens. */
  readonly credentials: CredentialStorePort;
}

/** What {@link createFeatures} needs from the core. */
export interface FeatureDeps {
  readonly installation: GitInstallation;
  readonly runner: GitRunner;
  readonly env: EnvPort;
  readonly fs: FileSystemPort;
  readonly spawner: ProcessSpawnerPort;
  readonly clock: ClockPort;
  readonly logger: Logger;
  readonly store: DocumentStorePort;
  readonly http: HttpClientPort;
  readonly limits: CoreLimits;
  readonly registry: RepositoryRegistry;
  readonly commandRegistry: CommandRegistry;
  readonly executor: CommandExecutor;
  readonly journal: UndoJournal;
  readonly local: LocalServices;
  readonly appState: AppStateService;
  readonly refs: RefsService;
  /** Closes the `cat-file` pools of a repository's read engine (before fetch/gc on Windows). */
  readonly disposePools: (repo: RepositoryInfo) => Promise<void>;
  readonly options?: FeatureOptions;
  readonly overrides?: FeatureOverrides;
}

/** The running features: services, method groups and shutdown. */
export interface FeatureStack {
  readonly features: CoreFeatures;
  /** The method groups, in registration order (remote, rewrite, hosting, productivity). */
  readonly groups: readonly MethodGroup[];
  /** Stops every service and engine pool. Never rejects. */
  dispose(): Promise<void>;
}

/** A platform name of the askpass bridge. */
function platformOf(env: EnvPort): 'linux' | 'darwin' | 'win32' {
  return env.platform;
}

/**
 * Builds the Round 2 services and method groups. Loads the persisted settings, profiles and
 * workspaces; a document that cannot be read is logged and the service starts from defaults.
 */
export async function createFeatures(d: FeatureDeps): Promise<FeatureStack> {
  const o = d.options ?? {};
  const ov = d.overrides ?? {};
  const log = d.logger.child({ module: 'features' });
  const cleanups: (() => Promise<void> | void)[] = [];
  const dispose = async (): Promise<void> => {
    for (const fn of cleanups.splice(0).reverse()) {
      try {
        await fn();
      } catch (e: unknown) {
        log.error('core.features.disposeFailed', { error: String(e) });
      }
    }
  };
  try {
    const base = {
      installation: d.installation,
      executor: d.runner,
      fs: d.fs,
      clock: d.clock,
      logger: d.logger,
    };

    // -- Engines --------------------------------------------------------------------------
    const { remote: remotePort } = createGitCliRemoteEngine({
      ...base,
      pools: { disposeFor: d.disposePools },
      ...(o.stallTimeoutMs === undefined ? {} : { stallTimeoutMs: o.stallTimeoutMs }),
    });
    const askpass = new AskpassBridge({
      tmpDir: d.env.tmpDir,
      runtime: { executable: process.execPath },
      platform: platformOf(d.env),
      clock: d.clock,
      logger: d.logger,
    });
    const rewriteEngine: RewriteEngine = createGitCliRewriteEngine({
      ...base,
      spawner: d.spawner,
      pool: (repo: RepositoryInfo) =>
        new CatFileBatchPool(d.runner, repo, {
          max: d.limits.catFilePerRepo,
          idleMs: d.limits.catFileIdleMs,
          inlineMaxBytes: d.limits.catFileInlineMaxBytes,
          installation: d.installation,
          clock: d.clock,
        }),
    });
    cleanups.push(() => rewriteEngine.dispose());
    const blame = createGitCliBlame(base);
    cleanups.push(() => {
      blame.cache.clear();
    });

    const credentials: CredentialStorePort =
      ov.credentialStore ??
      new GitCredentialStore({
        spawner: d.spawner,
        env: d.env,
        documents: d.store,
        clock: d.clock,
      });

    // -- Remote (0.3) and rewrite (0.4) -----------------------------------------------------
    const remote = createRemoteServices({
      executor: d.executor,
      remote: remotePort,
      clock: d.clock,
      logger: d.logger,
      fs: d.fs,
      askpass: { start: (h) => askpass.start(h) },
      credentialStore: credentials,
      merge: rewriteEngine.merge,
      rebase: rewriteEngine.rebase,
      ...(o.credentialTimeoutMs === undefined
        ? {}
        : { credentialTimeoutMs: o.credentialTimeoutMs }),
      ...(o.stallTimeoutMs === undefined ? {} : { stallTimeoutMs: o.stallTimeoutMs }),
    });
    cleanups.push(() => {
      remote.dispose();
    });
    for (const h of remote.handlers) d.commandRegistry.register(h);
    for (const h of createRewriteHandlers({ ports: rewriteEngine, fs: d.fs })) {
      d.commandRegistry.register(h);
    }
    const rewrite = createRewriteServices({
      executor: d.executor,
      journal: d.journal,
      ports: rewriteEngine,
      fs: d.fs,
      clock: d.clock,
    });

    // -- Hosting (0.5) ----------------------------------------------------------------------
    const integrations = createIntegrationServices({
      http: d.http,
      clock: d.clock,
      logger: d.logger,
      store: d.store,
      tokens: credentials,
      random: ov.random ?? { bytes: (n) => new Uint8Array(randomBytes(n)) },
      ...(o.oauthClients === undefined ? {} : { oauthClients: o.oauthClients }),
      ...(o.loopback === undefined ? {} : { loopback: o.loopback }),
      remotes: remote.remotes,
      fetch: remote.fetch,
      branches: d.local.branch,
      worktrees: d.local.worktree,
      refFetcher: remotePortRefFetcher(remotePort),
      providers: o.hostingProviders ?? defaultHostingProviders,
    });
    cleanups.push(() => {
      integrations.dispose();
    });

    // -- Productivity (0.6) -----------------------------------------------------------------
    const loadOrWarn = async (
      name: string,
      r: Promise<{ ok: boolean; error?: { code: string } }>,
    ) => {
      const loaded = await r;
      if (!loaded.ok) log.warn('core.features.loadFailed', { name, code: loaded.error?.code });
    };
    const settings = new SettingsService({
      store: d.store,
      clock: d.clock,
      logger: d.logger,
      platform: d.env.platform,
    });
    cleanups.push(() => {
      settings.dispose();
    });
    await loadOrWarn('settings', settings.load());
    const profiles = new ProfileService({
      store: d.store,
      clock: d.clock,
      logger: d.logger,
      tabs: d.appState.tabs,
      settings,
    });
    cleanups.push(() => {
      profiles.dispose();
    });
    await loadOrWarn('profiles', profiles.load());
    const notifications = new NotificationService({ settings, clock: d.clock, logger: d.logger });
    cleanups.push(() => {
      notifications.events.clear();
    });

    const workspaces = createWorkspaceServices({
      store: d.store,
      clock: d.clock,
      logger: d.logger,
      fs: d.fs,
      sessions: d.registry,
      fetch: remote.fetch,
      pull: remote.pull,
      pullRequests: integrations.pullRequests,
      issues: integrations.issues,
    });
    cleanups.push(() => {
      workspaces.dispose();
    });
    await loadOrWarn('workspaces', workspaces.load());

    const search = new SearchIndex({
      clock: d.clock,
      logger: d.logger,
      providers: [
        branchProvider(d.refs),
        tagProvider(d.refs),
        fileProvider(),
        repoProvider({
          list: () => d.registry.list(),
          events: { on: (k, fn) => d.registry.events.on(k, fn) },
        }),
        commandProvider(d.commandRegistry),
      ],
    });
    cleanups.push(() => {
      search.dispose();
    });
    const authors = new AuthorIndex({ logger: d.logger });

    registerWorkingFileHandlers(d.commandRegistry, { fs: d.fs });
    const files = new WorkingFileService({ executor: d.executor, fs: d.fs });

    const terminal = new TerminalService({
      pty: ov.pty ?? new NodePty(d.env),
      shell: o.shell ?? selectShell(d.env),
      clock: d.clock,
      logger: d.logger,
      listWorktrees: async (session, signal) => {
        const port = session.engine.worktree;
        if (port === undefined) return ok([]);
        const listed = await port.list(session.info, signal === undefined ? {} : { signal });
        return listed.ok ? ok(listed.value.map((w) => w.path)) : listed;
      },
    });
    cleanups.push(() => terminal.dispose());

    // -- Maintenance (1.0) ------------------------------------------------------------------
    const maintenance = createMaintenanceServices({
      executor: d.executor,
      clock: d.clock,
      fs: d.fs,
      join,
    });
    for (const h of maintenance.handlers) d.commandRegistry.register(h);

    // -- Session lifecycle: what a closed repository leaves behind --------------------------
    const closed = d.registry.events.on('repo.closed', ({ id }) => {
      remote.autoFetch.unregister({ id });
      integrations.forgetDecorations({ id });
      authors.forget(id);
      void terminal.closeSession(id);
    });
    cleanups.push(() => {
      closed.release();
    });

    const productivity: ProductivityStack = {
      blame,
      search,
      authors,
      settings,
      profiles,
      notifications,
      workspaces,
      files,
      terminal,
    };
    const groups: MethodGroup[] = [
      remoteMethods({ services: remote, sessions: d.registry, clock: d.clock }),
      rewriteMethods({ services: rewrite, sessions: d.registry, logger: d.logger }),
      hostingMethods({ services: integrations, sessions: d.registry }),
      productivityMethods({
        services: {
          blame,
          search,
          authors,
          settings,
          profiles,
          workspaces: workspaces.workspaces,
          launchpad: workspaces.launchpad,
          wip: workspaces.wip,
          files,
          terminal,
          notifications,
        },
        sessions: d.registry,
        logger: d.logger,
      }),
    ];
    return {
      features: { remote, rewrite, integrations, productivity, maintenance, credentials },
      groups,
      dispose,
    };
  } catch (e: unknown) {
    await dispose();
    throw e;
  }
}
