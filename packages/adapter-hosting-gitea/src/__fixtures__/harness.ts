/** Wires a `GiteaProvider` to a `FakeGitea` through `FakeHttpClient` (and a fake clock). */
import { ok, secret } from '@git-averse/kernel';
import { FakeClock, FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import type { ProviderContext } from '../hosting-port.js';
import { GiteaProvider } from '../provider.js';

import { FakeGitea } from './fake-gitea.js';

export const host = 'git.example.test';
export const goodToken = 'fake-gitea-token-0001';

export interface Rig {
  readonly world: FakeGitea;
  readonly http: FakeHttpClient;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
  readonly provider: GiteaProvider;
  connect(token: string | null, baseUrl?: string): GiteaProvider;
}

/** A world with users `ann` (the token owner) and `bob`, repo `acme/app` and nothing else. */
export function makeRig(opts: { baseUrl?: string; token?: string | null } = {}): Rig {
  const origin = opts.baseUrl === undefined ? `https://${host}` : new URL(opts.baseUrl).origin;
  const sub = opts.baseUrl === undefined ? '' : new URL(opts.baseUrl).pathname.replace(/\/$/, '');
  const world = new FakeGitea(host, `${origin}${sub}`);
  world.addUser('ann', goodToken);
  world.addUser('bob', 'fake-gitea-token-0002');
  const http = new FakeHttpClient();
  http.route(
    () => true,
    (req) => {
      const r = world.handle(req);
      return {
        status: r.status,
        ...(r.headers === undefined ? {} : { headers: r.headers }),
        ...(r.body === undefined ? {} : { body: r.body }),
      };
    },
  );
  const clock = new FakeClock();
  const logger = new RecordingLogger();
  const connect = (token: string | null, baseUrl?: string): GiteaProvider => {
    const ctx: ProviderContext = {
      http,
      clock,
      logger,
      host,
      ...(baseUrl === undefined ? {} : { baseUrl }),
      token: () => Promise.resolve(ok(token === null ? null : secret(token))),
    };
    return new GiteaProvider(ctx);
  };
  const token = opts.token === undefined ? goodToken : opts.token;
  return { world, http, clock, logger, provider: connect(token, opts.baseUrl), connect };
}
