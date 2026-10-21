/**
 * @git-averse/api (module M-19): the boundary. zod schemas are the single source of the wire
 * types; DTO mappers redact; `ApiServer` validates, cancels, correlates, throttles and fans out
 * events; `ApiClient` calls it over `InProcessTransport` or `MessagePortTransport`; method groups
 * for reads and app state. Features F-149, F-150, F-019, F-001, F-007, F-022, F-025, F-027,
 * F-032, F-033.
 *
 * Deviations from the plan's interface sketch (implementation-plan.md, M-19), kept minimal:
 *
 * 1. Envelopes: a request may carry `meta` (`correlationId`, `priority`, `timeoutMs`) so the
 *    client's `timeoutMs` and correlation ids reach the server; the deadline is enforced by the
 *    server's clock (the client has no clock). `Transport` adds an optional `onClose`, used to
 *    abort in-flight requests of a dead connection and to fail pending client calls.
 * 2. `RequestContext` adds `options` (CallOptions for services), `logger`, `limits`,
 *    `watchRepo`/`unwatchRepo` (repository event scoping per connection: `repos.open` subscribes
 *    the calling connection to that repository's events) and `emit` takes the optional scope.
 *    `MethodGroup` adds an optional `start(sink): Release` through which groups bridge service
 *    events to the server; `TypedMethodGroup<K>` and `defineMethod` type the handlers.
 * 3. `ApiServer` adds `DispatchOptions` (`signal`), `validateResults` (results are parsed with
 *    their schema, which also strips undeclared fields; off by default because it is a full zod
 *    parse per answer on the event loop, on in the test rigs), and read-only
 *    `methodNames`/`eventNames`/`connectionCount`. A method or event registered twice throws at
 *    construction (composition defect).
 * 4. `ApiClient<M, E>` is generic with the Round 1 tables as defaults (later groups extend
 *    them); `call` options add `priority`, `correlationId` and `requestId` (so a caller can
 *    `cancel(id)`); a peer close answers pending calls with `Io`. With an optional `clock`
 *    the client enforces `timeoutMs` itself as well, so a call never hangs on a dead peer.
 * 5. `ApiMethods` param/result types are `z.infer` of schemas without transforms or defaults,
 *    so input and output types coincide; defaults are applied by the handlers.
 * 6. `dto` has additional mappers (refsView, commitDetails, graphHandle, repository, ...);
 *    `graphRowsFromDto` decodes the columnar rows. `GraphRowsDto` is columnar: typed arrays
 *    preserved on MessagePort, base64 through `wireJson` (the JSON codec for text transports).
 * 7. `readMethods(deps)` creates the query services it is not given (`services`), so hosts pass
 *    only the registry, clock and logger; `graph.progress` is forwarded only for handles already
 *    returned by `graph.open`/`graph.setFilters` (the answer carries the first page's progress).
 *    `log` events come from a `LogEventSink` the host adds to its logger.
 * 8. `appStateMethods`: `appstate.get` takes `{ key }` (plus `repoKey` for `repoUi`);
 *    `appstate.set` takes `{ key, op, ... }` (recents touch/remove/markMissing, favourites
 *    add/remove, tabs set, repoUi update).
 * 9. Integration tests cannot use the git CLI engine: `@git-averse/api` may not import
 *    `@git-averse/git-cli-engine`, not even in tests (package-graph.json). The end-to-end flows
 *    run on real fixture repositories served through the in-memory read model re-synchronised
 *    from git (as the application package's integration tests do); host-node (M-23) reruns them
 *    through `createCore` with the CLI engines.
 */
export {
  isEnvelope,
  envelopeSchema,
  type ClientTransport,
  type Envelope,
  type EnvelopeKind,
  type RequestMeta,
  type ServerTransport,
  type Transport,
} from './envelope.js';
export {
  API_PROTOCOL_VERSION,
  maxWindowRowsLimit,
  schemas,
  type ApiEventName,
  type ApiEvents,
  type ApiMethodName,
  type ApiMethods,
  type CommitQueryParam,
  type DiffOptionsParam,
  type DiffSpecParam,
  type GraphFiltersParam,
} from './schemas/methods.js';
export {
  GRAPH_EDGE_WORDS,
  errorDtoSchema,
  jsonValueSchema,
  type AvatarRefDto,
  type BlobDto,
  type BlobInfoDto,
  type CommitDetailsDto,
  type CommitDto,
  type CommitSummaryDto,
  type DiffDto,
  type DoctorCheck,
  type ErrorDto,
  type FileDiffDto,
  type GraphHandleDto,
  type GraphRowsDto,
  type IdentityDto,
  type JsonValue,
  type LogRecordDto,
  type RefDto,
  type RefsViewDto,
  type RepoSummaryDto,
  type RepositoryInfoDto,
  type RowLabelDto,
  type StashDto,
  type StatusDto,
  type SyntheticRowDto,
} from './schemas/common.js';
export { dto, graphRowsFromDto, type GraphEdgeDto, type GraphRowDto } from './dto.js';
export {
  defaultApiLimits,
  defineMethod,
  type ApiLimits,
  type EventScope,
  type EventSink,
  type MethodGroup,
  type MethodSpec,
  type RequestContext,
  type TypedMethodGroup,
} from './method-group.js';
export { ApiServer, type ApiServerDeps, type DispatchOptions } from './server.js';
export {
  ApiClient,
  type ApiCallOptions,
  type ApiClientOptions,
  type EventTable,
  type MethodTable,
} from './client.js';
export { InProcessTransport, type InProcessOptions } from './transports/in-process.js';
export {
  MessagePortTransport,
  type MessagePortLike,
  type MessagePortTransportOptions,
} from './transports/message-port.js';
export { envelopeFromJson, envelopeToJson, fromBase64, toBase64, wireJson } from './wire-json.js';
export {
  readMethodNames,
  readEventNames,
  readMethods,
  type ReadDefaults,
  type ReadDeps,
  type ReadMethodName,
  type ReadRegistry,
  type ReadServices,
} from './groups/read-methods.js';
export {
  appStateMethodNames,
  appStateMethods,
  type AppStateDeps,
  type AppStateMethodName,
} from './groups/appstate-methods.js';
export { LogEventSink, type LogSource } from './groups/log-events.js';
