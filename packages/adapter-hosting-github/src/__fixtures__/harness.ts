/** Test wiring: simulator behind an `HttpClientPort`, provider factory, fake clock and logger. */
import {
  AppError,
  err,
  ok,
  secret,
  type AsyncResult,
  type CallOptions,
  type Secret,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';
import { FakeClock, RecordingLogger } from '@git-averse/testing';

import { githubProvider } from '../factory.js';
import type { HostingProviderPort } from '../hosting-port.js';

import { type GithubSimulator, TOKEN } from './github-server.js';

const encoder = new TextEncoder();

/** Serves requests from the simulator; honours abort, `maxResponseBytes` and `followRedirects`. */
export class SimHttp implements HttpClientPort {
  readonly requests: HttpRequest[] = [];
  /** Extra latency simulation: a hook that can reject or delay. */
  hook: ((req: HttpRequest) => Promise<AppError | undefined>) | undefined;
  constructor(readonly sim: GithubSimulator) {}

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    this.requests.push(req);
    if (o?.signal?.aborted === true) return err(AppError.cancelled());
    const hooked = await this.hook?.(req);
    if (hooked !== undefined) return err(hooked);
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k.toLowerCase()] = String(v);
    const url = new URL(req.url);
    const res = this.sim.handle({
      method: req.method,
      url,
      headers,
      body:
        typeof req.body === 'string'
          ? req.body
          : req.body === undefined
            ? undefined
            : new TextDecoder().decode(req.body),
    });
    const body = encoder.encode(res.body);
    if (req.maxResponseBytes !== undefined && body.length > req.maxResponseBytes)
      return err(
        AppError.create({
          code: 'Io',
          message: { key: 'x', fallback: 'too big' },
          retryable: false,
        }),
      );
    return ok({ status: res.status, headers: { ...res.headers }, body, url: req.url });
  }
}

export interface Harness {
  readonly provider: HostingProviderPort;
  readonly http: HttpClientPort;
  readonly clock: FakeClock;
  readonly logger: RecordingLogger;
}

export function makeProvider(
  http: HttpClientPort,
  opts: {
    host?: string;
    baseUrl?: string;
    token?: string | null;
    clock?: FakeClock;
    tokenFn?: () => AsyncResult<Secret | null>;
  } = {},
): Harness {
  const clock = opts.clock ?? new FakeClock();
  const logger = new RecordingLogger();
  const token = opts.token === undefined ? TOKEN : opts.token;
  const provider = githubProvider.create({
    http,
    clock,
    logger,
    host: opts.host ?? 'github.com',
    ...(opts.baseUrl === undefined ? {} : { baseUrl: opts.baseUrl }),
    token: opts.tokenFn ?? (async () => ok(token === null ? null : secret(token))),
  });
  return { provider, http, clock, logger };
}
