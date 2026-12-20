import { toQueryResult } from '@microsoft/rayfin-connector-fabric-semanticmodel';
import {
  queryFailure,
  requestAnswer,
  soleResult,
  type QueryExecutor,
  type RequestTransport,
  type TabularResult,
} from '@rayfin-migrate/kit';

import { getRayfinClient } from './rayfin-client';

/** Runs bound DAX through the app's `salesmodel` connector (declared in `rayfin/rayfin.yml`). */
export const executeSemanticModelQuery: QueryExecutor = async ({ name, dax }): Promise<TabularResult> => {
  const client = await getRayfinClient();
  // The runtime splits an answer by statement (`rayfin-client.ts`): a query alone is its first entry.
  const result = toQueryResult(soleResult(await client.connectors.salesmodel.executeQuery({ query: dax })));
  if (result.status === 'error') {
    // A guard's refusal becomes the kit's `refused` error; any other keeps its code (an HTTP status
    // or a service code), so that the kit's guard can tell a throttle from a failure.
    throw queryFailure(name, result.error);
  }
  return result.table;
};

/**
 * Sends a request (several statements in one text) through the same connector, and reads each
 * statement's table or error out of the answer, so that one sheet's failure is its own.
 */
export const sendSemanticModelRequest: RequestTransport = async ({ name, dax, parts }) => {
  const client = await getRayfinClient();
  const answer = await client.connectors.salesmodel.executeQuery({ query: dax });
  return requestAnswer(
    name,
    parts.map((part) => part.name),
    answer,
  );
};