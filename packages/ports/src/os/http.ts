/** HTTP client port (avatars in Round 1; hosting adapters later). */
import type { AsyncResult, CallOptions, Secret } from '@git-averse/kernel';

/** Request methods the core uses. */
export type HttpMethod = 'GET' | 'HEAD' | 'POST' | 'PUT' | 'PATCH' | 'DELETE';

/** An outgoing request. Header values that carry credentials are {@link Secret}s, never logged. */
export interface HttpRequest {
  readonly method: HttpMethod;
  /** Absolute `http:` or `https:` URL. */
  readonly url: string;
  readonly headers?: Readonly<Record<string, string | Secret>>;
  readonly body?: Uint8Array | string;
  /** Fail with `Io` instead of buffering a larger body. */
  readonly maxResponseBytes?: number;
  /** Follow 3xx redirects (default true). */
  readonly followRedirects?: boolean;
}

/** A complete response. Any status is `Ok`; interpreting 4xx/5xx is the caller's job. */
export interface HttpResponse {
  readonly status: number;
  /** Header names in lower case; repeated headers joined with `, `. */
  readonly headers: Readonly<Record<string, string>>;
  readonly body: Uint8Array;
  /** Final URL after redirects. */
  readonly url: string;
}

/** Performs HTTP requests through the host's network stack (proxy and CA settings applied). */
export interface HttpClientPort {
  /**
   * @returns Err with `Io` for network failures (`retryable`), `Timeout` when `o.timeoutMs`
   * elapses, `Cancelled` on abort, `InvalidArgument` for a malformed URL.
   */
  request(req: HttpRequest, o?: CallOptions): AsyncResult<HttpResponse>;
}
