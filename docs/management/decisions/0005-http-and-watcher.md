# ADR-0005: HTTP client and file watcher

- **Status:** Accepted
- **Date:** 2026-10-26

## Context

[ADR-0004](0004-rust-and-gpui.md) makes the Rust core runtime-agnostic: standard futures and the smol family, no tokio. `cargo xtask check-crate-graph` rejects `tokio`, `async-std` and `async-trait` anywhere in the resolved dependency graph. ADR-0004 left two choices to wave 3 of the [Rust port plan](../rust-port-plan.md): the HTTP client and the file-watcher crate of `gitaverse-adapter-os` (the port of `packages/adapter-node`).

**HTTP.** `HttpClientPort` (in `gitaverse-ports`) buffers: one request in, one `HttpResponse` out, behind a `BoxFuture`. Its users are avatars and the six hosting adapters, later also OAuth token exchange. The TypeScript `NodeHttpClient` (undici) defines the behaviour to keep:

- an optional `http://` proxy with credentials, through which every request tunnels with `CONNECT`, plain `http://` targets included (the integration test checks the tunnel target and the `Proxy-Authorization: Basic` header);
- an optional PEM file of trusted CAs, which replaces the default roots (Node's `ca` option);
- a deadline (default 30 s) that covers the whole exchange, body included; cancellation through the call options;
- redirects followed by the adapter, not the library: at most 10, 303 (and 301/302 for `POST`) switch to `GET`, and credential headers are dropped when a redirect leaves the origin;
- `maxResponseBytes` enforced while the body streams in;
- errors: `InvalidArgument` (bad URL, bad proxy URL), `Timeout`, `Cancelled`, `Io` (retryable) for network failures, `Io` for an oversized body, a missing CA file and a closed client.

The task also asks for rustls rather than OpenSSL, and for an async interface usable from GPUI and smol.

**Watcher.** The TypeScript `NodeFileWatcher` has two levels. Git directories get shallow `fs.watch` watches on the git dir, the common dir, every directory under `refs/`, `worktrees/` and its children, and `reftable/`, with a rescan when directories come or go. Worktrees get `@parcel/watcher` (recursive, with native ignore patterns). On Linux, parcel never sees directories created before it watched them, so the adapter lists them and covers them with extra shallow watchers (`ShallowTree`). Batches are coalesced on injected timers (`BatchCoalescer`: 50 ms window, `overflow` above 10,000 paths). When the OS runs out of watches (`ENOSPC`, `EMFILE`), the backend becomes `none` and the call fails with `Io` and `reason: 'watchLimit'`.

## Options considered

### HTTP client

| Option | Pros | Cons |
|---|---|---|
| `isahc` 2.0 (libcurl) | Mature proxy and TLS options; runs its own agent thread, so it works on any executor | Builds libcurl from C; OpenSSL on Linux by default (curl's rustls backend is experimental); large |
| **`ureq` 3.4 on the `blocking` pool** | Pure Rust, rustls; `CONNECT` proxy with Basic credentials for every target (as undici); custom root certificates and the OS verifier; `max_redirects(0)`; per-request timeouts; a streaming body reader with a byte limit; small dependency tree; no tokio | Blocking I/O: one pool thread per request in flight. A blocking read cannot be interrupted, so a cancelled request returns at once but its thread runs until the next read, the deadline or the server's answer. HTTP/1.1 only |
| `async-h1` + `futures-rustls` | Async and smol-native | Unmaintained since 2022 (the async-std era `http-types` stack); no connection pool, proxy or redirects |
| `hyper` 1 + `smol-hyper` | Async, HTTP/2, real cancellation when a future is dropped | `hyper` itself depends on `tokio` (its `sync` feature), which the crate-graph check bans; the client pool, proxy and TLS connectors of `hyper-util` need tokio; `smol-hyper` 0.1 is young; much to build ourselves |
| `reqwest` 0.13 on a private tokio runtime thread (the ADR-0004 fallback) | The most complete client | Puts tokio in the graph (needs an exception to the ban) and runs a second runtime next to GPUI's executors |

### File watcher

| Option | Pros | Cons |
|---|---|---|
| **`notify` 8.2 alone** | inotify, FSEvents, `ReadDirectoryChangesW` and kqueue; non-recursive and recursive modes; reports queue overflow (`Flag::Rescan`) and watch exhaustion (`ErrorKind::MaxFilesWatch`) | No ignore patterns: its recursive inotify mode adds a watch for every directory, ignored ones (`node_modules`, `target`) included; callbacks run on its own thread |
| `notify` + `notify-debouncer-full` 0.7 | Rename stitching, file-id cache | Its timer thread runs on real time, so the coalescing cannot run on a `FakeClock` (the TS coalescer tests drive injected timers); the file-id cache walks the whole tree when a watch starts; its event shape is richer than `WatchBatch` (paths plus `overflow`), which is all the port needs |
| `notify` 9.0 | Newer API | Release candidate only (`9.0.0-rc.6`) |
| `@parcel/watcher` through FFI | Same backend as TypeScript | C++ library and `unsafe` FFI (forbidden by ADR-0004) |

## Decision

1. **HTTP: `ureq` 3.4.2, called on the `blocking` thread pool (1.7.0).** `gitaverse-adapter-os` implements `HttpClientPort` as follows:
   - Each request runs in `blocking::unblock`. The returned future races it with `opts.cancel.cancelled()` and a deadline on the adapter's clock (`CancellationToken::with_timeout`), so `Cancelled` and `Timeout` come back at once. The blocking job gets ureq's `timeout_global` set to the remaining deadline, so no worker outlives it. Between body chunks it checks a cancellation flag. A custom ureq connector that keeps a socket handle and shuts the socket down on cancel is allowed as a refinement.
   - The agent is configured explicitly: `http_status_as_error(false)` (every status is `Ok`), `max_redirects(0)` (the adapter follows redirects with the TypeScript rules), `proxy(None)` unless the options name one (ureq would otherwise read `HTTP_PROXY`/`HTTPS_PROXY` from the environment, which TypeScript does not), the user agent from the options, and no compression features (undici's `request` does not decompress either).
   - **TLS is rustls 0.23 with the ring provider**, passed to ureq with `TlsConfig::unversioned_rustls_crypto_provider`. The ureq features are `rustls-no-provider` and `platform-verifier`, so neither `webpki-roots` nor `aws-lc-rs` is built, and there is no OpenSSL (`openssl-probe` only locates certificate files on Linux). The default roots are the operating system's trust store (`RootCerts::PlatformVerifier`: Windows CryptoAPI, macOS Security.framework, the system bundle on Linux). With a CA file, the roots are exactly the certificates of that file (`RootCerts::Specific`, parsed with `ureq::tls::parse_pem`), as Node's `ca` option replaces the defaults.
   - The proxy is an `http://` URL, and every request is tunnelled with `CONNECT`, as undici does. Any other proxy scheme is `InvalidArgument`, as in TypeScript, although ureq could do SOCKS. *Amended during the wave 3 audit:* `ureq::Proxy` sends the URL's user info as it is written (`p%40ss` stays encoded, and characters the `http` crate refuses in an authority cannot be sent at all), while undici percent-decodes user name and password before building `Proxy-Authorization: Basic`. So the adapter does not configure a ureq proxy (`proxy(None)`). It builds the agent with `Agent::with_parts`: a resolver that resolves the proxy for every target (the proxy resolves the target name), and a connector chain of its own `CONNECT` connector (decoded credentials, sent only when both parts are non-empty, as undici does), ureq's `TcpConnector` and `RustlsConnector`. These connector and resolver traits are ureq's `unversioned` API, so a ureq upgrade must re-run the proxy integration tests.
   - The body is read with `with_config().limit(max + 1)` and compared with `max`: ureq fails as soon as `limit` bytes were read, even at the end of the body.
   - Errors: ureq `Timeout` past our deadline is `Timeout`; `HostNotFound`, `ConnectionFailed`, `ConnectProxyFailed`, `Io` and `Tls` are retryable `Io`; `BadUri` and `http::Error` are `InvalidArgument`.
2. **Watcher: `notify` 8.2.0 without a debouncer** (default features off, `macos_fsevent` on):
   - Git directories: non-recursive watches on the TypeScript target set, added and removed by the rescan. This is the port of `DirWatchSet`. *Amended during the wave 3 audit:* the text first said "one notify watcher per `watch_git_dir` call". The adapter instead shares one notify watcher (one inotify instance on Linux, one dispatch thread) per `OsFileWatcher` across every git-dir and worktree watch, and routes events to each watch by path. This saves an inotify instance per repository (`max_user_instances` defaults to 128) and is recorded as deviation 9 in `gitaverse-adapter-os/PARITY.md`.
   - Worktrees on macOS and Windows: one recursive watch on the root (one FSEvents stream, one `ReadDirectoryChangesW` handle). The adapter drops events under ignored paths. `backend()` is `Parcel` (recursive native, as the `gitaverse-ports` documentation maps it).
   - Worktrees on Linux: non-recursive watches per non-ignored directory, with the `ShallowTree` logic for directories created later (list them when they appear, report their entries, watch them), capped by `maxWatchedDirs` (then `overflow`). `backend()` is `Fs`. notify's recursive inotify mode is not used, because it would also watch ignored trees and exhaust `max_user_watches`. *Amended 2026-10-29 (open latency):* the ignore list the session passes was empty until then, so every git-ignored tree was watched (14,208 watches in this repository, 13,742 under `target/`, and 3.4 to 6.4 s before the first status read; 454 watches and 15 ms after the change). `WatcherHub` now passes the topmost directories an ignore pattern matches (`git status --ignored=matching`) and starts the worktree watch in the background instead of before `open` returns.
   - Coalescing is the port of `BatchCoalescer` on the injected `TimerSource`, so tests drive it with `FakeClock`. A notify rescan event (queue overflow, FSEvents "must scan subdirectories") sets `overflow`.
   - `ErrorKind::MaxFilesWatch`, `ENOSPC` and `EMFILE` switch `backend()` to `None`, log a warning and fail with `Io`, `reason: watchLimit`.
   - notify calls back on its own thread, which only feeds the coalescer (a `std` mutex, no await). Dropping the `Release` removes that watch's paths from the shared watcher. A `watch_*` future dropped before it resolves also closes what it had started: the `Release` is built on the pool thread, so dropping the task's output releases it.
3. **Other wave-3 dependencies:** `portable-pty` 0.9.0 for `gitaverse-adapter-pty`, with its blocking reader and writer on the `blocking` pool; `url` 2.5.8 (WHATWG parsing, origins, `URLSearchParams`) for the hosting adapters. Versions are pinned in `Cargo.lock` to releases at least two weeks old: `notify` 8.2.1 and `ureq` 3.5.0 came out days before this decision.
4. **Shared hosting helpers: `gitaverse-hosting-common`.** The six TypeScript hosting packages share no code. Each copies its HTTP client loop, JSON readers and error mapping, and leans on JavaScript built-ins that Rust lacks (`Date.parse`, `Number`, `encodeURIComponent`, `URLSearchParams`, `TextDecoder`, `btoa`). The new crate ports these built-ins once (V8 semantics, tested against values recorded with Node), together with the JSON readers, the `Authorization` values, backoff, a cancellable sleep and, behind the `test-support` feature, a loopback HTTP server and test client (the port of the six `__fixtures__/undici-http*.ts` files). The request loop, retry and rate-limit policy and error mapping stay in each adapter, because the providers differ there. Hosting adapters do not depend on `gitaverse-adapter-os`, as the TypeScript packages do not import `adapter-node`.

## Consequences

**Positive**

- No tokio, no OpenSSL, no `unsafe` in our code. The only C in the new graph is ring's (C and assembly).
- Certificates trusted by the operating system work for avatars and hosting calls. That includes corporate CAs, which git itself trusts on Windows and macOS.
- The watcher keeps the TypeScript two-level design, and its coalescing is deterministic in tests.
- Hosting adapters share one tested implementation of the JavaScript semantics their mappers depend on.

**Negative / costs**

- **Cross-linting needs a C cross compiler.** ring's build script compiles C for the target, also under `cargo clippy`. Native builds have one (MSVC, Xcode, gcc), but the CI job `rust-cross` (clippy for `x86_64-pc-windows-gnu` and `aarch64-apple-darwin` on Ubuntu) does not. It needs mingw-w64 (`gcc-mingw-w64-x86-64`) for Windows and a C compiler that can target macOS for `aarch64-apple-darwin`: `clang` without the macOS SDK fails on `TargetConditionals.h`, while `zig cc` works. Both cross-checks pass with `zig cc` 0.17 as `CC_<target>`. Alternatively the job runs on native `windows-latest` and `macos-latest` runners, which the wave-3 gate needs anyway for the watcher, spawner and pty tests.
- One pool thread per request in flight, and a cancelled request keeps its thread until its next read or deadline. The `blocking` pool caps threads (500), and avatar and hosting traffic is small.
- No HTTP/2. The hosting REST APIs and avatars work over HTTP/1.1.
- **Deviation:** default trust roots are the OS store, where Node used its bundled Mozilla list. This is recorded in `gitaverse-adapter-os/PARITY.md` when the client is ported.
- **Deviation:** on Linux the worktree backend reports `Fs`, where TypeScript reported `parcel`.
- **Licences:** `notify` is CC0-1.0, a public-domain dedication without conditions. It is accepted here and belongs in the licence list of the coding standards §1. `webpki-root-certs` (CDLA-Permissive-2.0) is in `Cargo.lock` only as a `wasm32` dependency of `rustls-platform-verifier` and is never built for our targets. Everything else added is MIT, Apache-2.0, ISC, BSD, Unicode-3.0 or Unlicense/MIT.

**Revisit** with a new ADR if HTTP/2 or many long-running concurrent requests become necessary (an async client such as hyper, if it drops its tokio dependency), and when `notify` 9 is stable.
