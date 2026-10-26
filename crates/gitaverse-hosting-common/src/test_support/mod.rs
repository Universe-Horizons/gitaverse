//! Test helpers for the hosting adapters' integration tests (feature `test-support`).
//!
//! - [`LoopbackServer`]: an HTTP/1.1 server on `127.0.0.1` that answers from a handler and
//!   records every request, the counterpart of the `node:http` servers of the TS
//!   `*.int.test.ts` files (`local-server.int.test.ts`, `socket.int.test.ts`,
//!   `gitlab.http.int.test.ts`, the fake servers of Azure, Gitea and Bitbucket Cloud).
//! - [`TestHttpClient`]: a plain-HTTP `HttpClientPort`, the counterpart of the TS
//!   `__fixtures__/undici-http*.ts` clients. Hosting adapters do not depend on the OS adapter,
//!   so their tests bring their own minimal client, as in TypeScript.
//!
//! Tests that need no socket use `gitaverse_testing::FakeHttpClient` (TS undici `MockAgent`).
//! Nothing here talks to anything but the loopback interface.

mod client;
mod server;

pub use client::TestHttpClient;
pub use server::{LoopbackResponse, LoopbackServer, RecordedRequest, Reply};
