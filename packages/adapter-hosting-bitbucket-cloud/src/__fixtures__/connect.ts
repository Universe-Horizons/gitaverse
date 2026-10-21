/** Wires the adapter to a `FakeBitbucket` through `FakeHttpClient`. */
import { err, ok, secret, type Secret } from '@git-averse/kernel';
import { FakeHttpClient, RecordingLogger } from '@git-averse/testing';

import { bitbucketCloudProvider } from '../index.js';
import type { HostingProviderPort } from '../provider-types.js';

import { type FakeBitbucket, InstantClock, ann, token } from './fake-bitbucket.js';

export interface Connection {
  readonly provider: HostingProviderPort;
  readonly http: FakeHttpClient;
  readonly clock: InstantClock;
  readonly logger: RecordingLogger;
}

export function connect(
  world: FakeBitbucket,
  tok: Secret | null = token(ann, 'app'),
  opts: { readonly baseUrl?: string; readonly host?: string } = {},
): Connection {
  const http = new FakeHttpClient();
  http.route(
    () => true,
    (r) => world.respond(r),
  );
  const clock = new InstantClock();
  const logger = new RecordingLogger();
  const provider = bitbucketCloudProvider.create({
    http,
    clock,
    logger,
    host: opts.host ?? 'bitbucket.org',
    ...(opts.baseUrl === undefined ? {} : { baseUrl: opts.baseUrl }),
    token: () => Promise.resolve(ok(tok)),
  });
  return { provider, http, clock, logger };
}

/** A connection whose token lookup fails. */
export function connectWithTokenError(world: FakeBitbucket): Connection {
  const http = new FakeHttpClient();
  http.route(
    () => true,
    (r) => world.respond(r),
  );
  const clock = new InstantClock();
  const logger = new RecordingLogger();
  const provider = bitbucketCloudProvider.create({
    http,
    clock,
    logger,
    host: 'bitbucket.org',
    token: () =>
      Promise.resolve(
        err({
          code: 'AuthFailed' as const,
          message: { key: 'x', fallback: 'token gone' },
          retryable: false,
          details: {},
        }),
      ),
  });
  return { provider, http, clock, logger };
}

export { secret };
