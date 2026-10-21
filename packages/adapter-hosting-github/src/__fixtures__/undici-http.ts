/**
 * An `HttpClientPort` over undici with a `MockAgent`: the simulator answers as the network for
 * `https://api.github.com` and `https://ghe.example.com`. Hosting adapters may not import
 * adapter-node, so integration tests build their own minimal client here.
 */
import { MockAgent, request as undiciRequest } from 'undici';

import { AppError, err, ok, type AsyncResult, type CallOptions } from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

import type { GithubSimulator } from './github-server.js';

class UndiciHttp implements HttpClientPort {
  constructor(private readonly agent: MockAgent) {}

  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k] = String(v);
    try {
      const res = await undiciRequest(req.url, {
        method: req.method,
        headers,
        ...(req.body === undefined ? {} : { body: req.body }),
        dispatcher: this.agent,
        ...(o?.signal === undefined ? {} : { signal: o.signal }),
        maxRedirections: 0,
      });
      const body = new Uint8Array(await res.body.arrayBuffer());
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(res.headers))
        out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : (v ?? '');
      return ok({ status: res.statusCode, headers: out, body, url: req.url });
    } catch (e) {
      if (o?.signal?.aborted === true) return err(AppError.cancelled());
      return err(
        AppError.create({
          code: 'Io',
          message: { key: 'test.net', fallback: String(e) },
          retryable: true,
        }),
      );
    }
  }
}

/** Mounts `sim` on `origin` (no path) behind a MockAgent and returns the client. */
export function mountSimulator(
  sims: readonly { readonly origin: string; readonly sim: GithubSimulator }[],
): { http: HttpClientPort; agent: MockAgent; dispose: () => Promise<void> } {
  const agent = new MockAgent();
  agent.disableNetConnect();
  for (const { origin, sim } of sims) {
    agent
      .get(origin)
      .intercept({ path: () => true, method: () => true })
      .reply((opts) => {
        const url = new URL(opts.path, origin);
        const headers: Record<string, string> = {};
        const raw = opts.headers as Record<string, string | string[]> | undefined;
        for (const [k, v] of Object.entries(raw ?? {}))
          headers[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : v;
        const res = sim.handle({
          method: opts.method,
          url,
          headers,
          body: typeof opts.body === 'string' ? opts.body : undefined,
        });
        return {
          statusCode: res.status,
          data: res.body,
          responseOptions: { headers: res.headers },
        };
      })
      .persist();
  }
  return { http: new UndiciHttp(agent), agent, dispose: () => agent.close() };
}
