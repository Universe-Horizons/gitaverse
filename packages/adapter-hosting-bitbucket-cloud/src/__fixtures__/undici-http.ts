/** A real `HttpClientPort` over undici for integration tests against a local server. */
import { request } from 'undici';

import {
  AppError,
  abortReason,
  err,
  linkSignals,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

export class UndiciHttpClient implements HttpClientPort {
  async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
    const headers: Record<string, string> = {};
    for (const [k, v] of Object.entries(req.headers ?? {})) headers[k] = v;
    const timeout = o?.timeoutMs === undefined ? undefined : AbortSignal.timeout(o.timeoutMs);
    const linked = linkSignals(o?.signal, timeout);
    try {
      const res = await request(req.url, {
        method: req.method,
        headers,
        ...(req.body === undefined ? {} : { body: req.body }),
        maxRedirections: 0,
        signal: linked.signal,
      });
      const chunks: Buffer[] = [];
      let size = 0;
      for await (const chunk of res.body) {
        const b = chunk as Buffer;
        size += b.length;
        if (req.maxResponseBytes !== undefined && size > req.maxResponseBytes) {
          res.body.destroy();
          return err(
            AppError.create({
              code: 'Io',
              message: { key: 'test.tooLarge', fallback: 'Response too large.' },
            }),
          );
        }
        chunks.push(b);
      }
      const out: Record<string, string> = {};
      for (const [k, v] of Object.entries(res.headers)) {
        if (v !== undefined) out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : v;
      }
      return ok({
        status: res.statusCode,
        headers: out,
        body: new Uint8Array(Buffer.concat(chunks)),
        url: req.url,
      });
    } catch (e: unknown) {
      if (o?.signal?.aborted === true) return err(abortReason(o.signal));
      if (e instanceof Error && (e.name === 'TimeoutError' || e.name === 'AbortError'))
        return err(AppError.timeout(o?.timeoutMs ?? 0));
      return err(
        AppError.create({
          code: 'Io',
          retryable: true,
          message: { key: 'test.net', fallback: 'Network failure.' },
          cause: e,
        }),
      );
    } finally {
      linked.release();
    }
  }
}
