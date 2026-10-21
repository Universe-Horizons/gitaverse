/** Type tests (ADR-0003 layer T) of the remote engine's public surface. */
import { describe, expectTypeOf, it } from 'vitest';

import type { RepositoryInfo } from '@git-averse/domain';
import type { StreamingParser } from '@git-averse/git-cli-parsers';
import type { AsyncResult, Release, Result, ResultStream, Secret } from '@git-averse/kernel';

import {
  type AskpassBridge,
  type ProgressParser,
  createGitCliRemoteEngine,
  type AskpassSession,
  type FetchResult,
  type GitCliRemoteEngineDeps,
  type NetworkOperation,
  type ProgressEvent,
  type PushResult,
  type RemoteEngine,
  type RemotePort,
} from './index.js';

describe('remote public types', () => {
  it('createGitCliRemoteEngine returns exactly { remote: RemotePort }', () => {
    expectTypeOf(createGitCliRemoteEngine).parameter(0).toEqualTypeOf<GitCliRemoteEngineDeps>();
    expectTypeOf(createGitCliRemoteEngine).returns.toEqualTypeOf<RemoteEngine>();
    expectTypeOf<keyof RemoteEngine>().toEqualTypeOf<'remote'>();
    expectTypeOf<RemoteEngine['remote']>().toEqualTypeOf<RemotePort>();
  });

  it('network operations are result streams of progress events with a typed result', () => {
    expectTypeOf<NetworkOperation<FetchResult>>().toExtend<ResultStream<ProgressEvent>>();
    expectTypeOf<NetworkOperation<PushResult>['result']>().toEqualTypeOf<
      Promise<Result<PushResult>>
    >();
    expectTypeOf<RemotePort['fetch']>().returns.toEqualTypeOf<NetworkOperation<FetchResult>>();
    expectTypeOf<RemotePort['list']>().parameter(0).toEqualTypeOf<RepositoryInfo>();
  });

  it('ProgressParser is a StreamingParser<ProgressEvent>', () => {
    expectTypeOf<ProgressParser>().toExtend<StreamingParser<ProgressEvent>>();
  });

  it('AskpassBridge.start yields { env } & Release and handlers answer with a Secret', () => {
    type Started = Awaited<ReturnType<AskpassBridge['start']>>;
    expectTypeOf<Started>().toExtend<Result<{ env: Readonly<Record<string, string>> } & Release>>();
    expectTypeOf<AskpassSession>().toExtend<Release>();
    type Handler = Parameters<AskpassBridge['start']>[0];
    expectTypeOf<ReturnType<Handler>>().toEqualTypeOf<AsyncResult<Secret | null>>();
  });
});
