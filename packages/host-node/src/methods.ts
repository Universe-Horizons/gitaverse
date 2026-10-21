/**
 * The typed method and event tables of everything `createCore` serves: the read and app-state
 * groups (`api`), local operations (`api-local`), remotes (`api-remote`), rewrites
 * (`api-rewrite`), hosting (`api-hosting`), productivity (`api-productivity`) and maintenance
 * (this package). A UI types its client as `ApiClient<HostMethods, HostEvents>`.
 */
import type { HostingEvents, HostingMethods } from '@git-averse/api-hosting';
import type { CoreEvents, CoreMethods } from '@git-averse/api-local';
import type { ProductivityEvents, ProductivityMethods } from '@git-averse/api-productivity';
import type { RemoteEvents, RemoteMethods } from '@git-averse/api-remote';
import type { RewriteEvents, RewriteMethods } from '@git-averse/api-rewrite';

import type { MaintenanceMethods } from './maintenance-methods.js';

/** Every method `createCore` serves. */
export type HostMethods = CoreMethods &
  RemoteMethods &
  RewriteMethods &
  HostingMethods &
  ProductivityMethods &
  MaintenanceMethods;

/** Every event `createCore` sends. */
export type HostEvents = CoreEvents &
  RemoteEvents &
  RewriteEvents &
  HostingEvents &
  ProductivityEvents;
