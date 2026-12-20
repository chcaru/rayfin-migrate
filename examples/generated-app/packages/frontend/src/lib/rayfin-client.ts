//-----------------------------------------------------------------------
// <copyright company="Microsoft Corporation">
//        Copyright (c) Microsoft Corporation.  All rights reserved.
//        Licensed under the MIT license. See LICENSE file in the project root for full license information.
// </copyright>
//-----------------------------------------------------------------------

import { RayfinClient, resolveRayfinConfig } from '@microsoft/rayfin-client';
import { browserSession } from '@microsoft/rayfin-auth';
import { connectorsService } from '@microsoft/rayfin-connectors';
import { wholeAnswers } from '@rayfin-migrate/kit';
import {
  connectorConfigs,
  connectorRuntimes,
  type AppConnectorsSchema,
} from './connectors';

export type AppClient = ReturnType<typeof createClient>;

let _client: Promise<AppClient> | undefined;

export class MissingRayfinConfigError extends Error {
  constructor(readonly missing: readonly string[]) {
    super(`Missing required Rayfin configuration: ${missing.join(', ')}`);
    this.name = 'MissingRayfinConfigError';
  }
}

/** Returns the app's typed auth and connector client. */
export async function getRayfinClient(): Promise<AppClient> {
  if (!_client) {
    _client = resolveClient().catch((error) => {
      _client = undefined;
      throw error;
    });
  }

  return _client;
}

async function resolveClient() {
  const resolved = await resolveRayfinConfig({
    apiUrl: import.meta.env.VITE_RAYFIN_API_URL,
    publishableKey: import.meta.env.VITE_RAYFIN_PUBLISHABLE_KEY,
    workspaceId: import.meta.env.VITE_FABRIC_WORKSPACE_ID,
    itemId: import.meta.env.VITE_FABRIC_ITEM_ID,
    portalUrl: import.meta.env.VITE_FABRIC_PORTAL_URL,
  });

  if (!resolved.baseUrl || !resolved.publishableKey) {
    throw new MissingRayfinConfigError([
      ...(!resolved.baseUrl ? ['apiUrl'] : []),
      ...(!resolved.publishableKey ? ['publishableKey'] : []),
    ]);
  }

  return createClient({
    baseUrl: resolved.baseUrl,
    publishableKey: resolved.publishableKey,
    runtimeConfig: resolved.runtimeConfig,
  });
}

function createClient(config: {
  baseUrl: string;
  publishableKey: string;
  runtimeConfig: Awaited<
    ReturnType<typeof resolveRayfinConfig>
  >['runtimeConfig'];
}) {
  return RayfinClient.create({
    ...config,
    auth: browserSession({ storage: true }),
    services: {
      connectors: connectorsService<AppConnectorsSchema>({
        configs: connectorConfigs,
        // Every Arrow answer is read whole by the kit (`answer.ts`), so that an error that follows
        // rows (a guard's refusal, a memory limit) reaches the app as an error. Split by
        // statement, so that a request's answer gives each statement its own result
        // (`semantic-model.ts` reads a query sent alone as the first).
        runtime: wholeAnswers(connectorRuntimes, { split: true }),
      }),
    },
  });
}
