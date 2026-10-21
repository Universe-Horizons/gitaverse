/**
 * An `HttpClientPort` over undici for integration tests. Hosting adapters may not import
 * adapter-node, so this fixture plays the host's HTTP client: no automatic redirects, a response
 * size cap, `Secret` header values unwrapped, lower-cased response headers.
 */
import { request, type Dispatcher } from 'undici';

import {
  AppError,
  abortReason,
  err,
  ok,
  type AsyncResult,
  type CallOptions,
} from '@git-averse/kernel';
import type { HttpClientPort, HttpRequest, HttpResponse } from '@git-averse/ports';

const defaultMax = 64 * 1024 * 1024;

function isAborted(signal: AbortSignal): boolean {
  return signal.aborted;
}

export function undiciHttpClient(dispatcher?: Dispatcher): HttpClientPort {
  return {
    async request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse> {
      if (o?.signal?.aborted === true) return err(abortReason(o.signal));
      const headers: Record<string, string> = {};
      for (const [k, v] of Object.entries(req.headers ?? {})) headers[k] = String(v);
      try {
        const res = await request(req.url, {
          method: req.method,
          headers,
          ...(req.body === undefined ? {} : { body: req.body }),
          ...(dispatcher === undefined ? {} : { dispatcher }),
          ...(o?.signal === undefined ? {} : { signal: o.signal }),
        });
        const max = req.maxResponseBytes ?? defaultMax;
        const chunks: Uint8Array[] = [];
        let size = 0;
        for await (const chunk of res.body) {
          const bytes = chunk as Uint8Array; // undici yields Buffers
          size += bytes.length;
          if (size > max) {
            res.body.destroy();
            return err(
              AppError.create({
                code: 'Io',
                message: {
                  key: 'http.tooLarge',
                  fallback: 'The response body exceeds the size limit.',
                },
                details: { maxResponseBytes: max },
              }),
            );
          }
          chunks.push(bytes);
        }
        const body = new Uint8Array(size);
        let at = 0;
        for (const c of chunks) {
          body.set(c, at);
          at += c.length;
        }
        const out: Record<string, string> = {};
        for (const [k, v] of Object.entries(res.headers)) {
          if (v !== undefined) out[k.toLowerCase()] = Array.isArray(v) ? v.join(', ') : v;
        }
        return ok({ status: res.statusCode, headers: out, body, url: req.url });
      } catch (e: unknown) {
        if (o?.signal !== undefined && isAborted(o.signal)) return err(abortReason(o.signal));
        return err(
          AppError.create({
            code: 'Io',
            retryable: true,
            message: {
              key: 'http.network',
              fallback: 'Network error: {message}',
              params: { message: e instanceof Error ? e.message : 'unknown' },
            },
          }),
        );
      }
    },
  };
}
