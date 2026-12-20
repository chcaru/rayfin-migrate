#!/usr/bin/env node
// Creates or updates the synthetic semantic model from the TMDL in this folder
// through the Fabric item definition API, then asks Power BI to calculate it.
//
// Environment:
//   FABRIC_WORKSPACE_ID  target workspace id (required)
//   FABRIC_TOKEN         bearer token for https://api.fabric.microsoft.com (required)
//   POWERBI_TOKEN        bearer token for https://analysis.windows.net/powerbi/api
//                        (optional; when set, the model is refreshed after deploy)
//   MODEL_NAME           display name (default: rfm-app-spike-model)
//
// Prints one JSON line with the model id and timings. Uses only Node built-ins.

import { readdir, readFile } from 'node:fs/promises';
import { dirname, join, relative, sep } from 'node:path';
import { fileURLToPath } from 'node:url';

const FABRIC = 'https://api.fabric.microsoft.com/v1';
const POWERBI = 'https://api.powerbi.com/v1.0/myorg';
const here = dirname(fileURLToPath(import.meta.url));

function required(name) {
  const value = process.env[name];
  if (!value) {
    throw new Error(`${name} is not set`);
  }
  return value;
}

const workspaceId = required('FABRIC_WORKSPACE_ID');
const fabricToken = required('FABRIC_TOKEN');
const powerBiToken = process.env.POWERBI_TOKEN;
const displayName = process.env.MODEL_NAME || 'rfm-app-spike-model';

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function fabric(method, path, body) {
  const response = await fetch(`${FABRIC}${path}`, {
    method,
    headers: {
      authorization: `Bearer ${fabricToken}`,
      'content-type': 'application/json',
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  if (response.status === 202) {
    return waitForOperation(response);
  }
  const text = await response.text();
  if (!response.ok) {
    throw new Error(`${method} ${path} -> ${response.status}: ${text}`);
  }
  return text ? JSON.parse(text) : undefined;
}

// Long-running operations answer 202 with a Location header to poll.
async function waitForOperation(accepted) {
  const location = accepted.headers.get('location');
  if (!location) {
    throw new Error('202 without a Location header');
  }
  for (;;) {
    const retryAfter = Number(accepted.headers.get('retry-after') ?? '2');
    await sleep(Math.max(1, retryAfter) * 1000);
    const poll = await fetch(location, {
      headers: { authorization: `Bearer ${fabricToken}` },
    });
    const state = await poll.json();
    if (state.status === 'Succeeded') {
      const result = await fetch(`${location}/result`, {
        headers: { authorization: `Bearer ${fabricToken}` },
      });
      return result.ok ? result.json() : undefined;
    }
    if (state.status === 'Failed') {
      throw new Error(`operation failed: ${JSON.stringify(state.error ?? state)}`);
    }
  }
}

async function collectParts() {
  const parts = [];
  async function walk(directory) {
    for (const entry of await readdir(directory, { withFileTypes: true })) {
      const full = join(directory, entry.name);
      if (entry.isDirectory()) {
        await walk(full);
      } else if (entry.name.endsWith('.tmdl') || entry.name === 'definition.pbism') {
        const content = await readFile(full);
        parts.push({
          path: relative(here, full).split(sep).join('/'),
          payload: content.toString('base64'),
          payloadType: 'InlineBase64',
        });
      }
    }
  }
  await walk(here);
  return parts;
}

async function refresh(modelId) {
  const url = `${POWERBI}/groups/${workspaceId}/datasets/${modelId}/refreshes`;
  const headers = {
    authorization: `Bearer ${powerBiToken}`,
    'content-type': 'application/json',
  };
  const start = await fetch(url, {
    method: 'POST',
    headers,
    body: JSON.stringify({ type: 'full' }),
  });
  if (start.status !== 202) {
    throw new Error(`refresh -> ${start.status}: ${await start.text()}`);
  }
  // Match our own refresh in the history: after an update the latest entry may still be the
  // previous, completed refresh.
  const requestId = start.headers.get('requestid');
  for (;;) {
    await sleep(3000);
    const history = await fetch(`${url}?$top=5`, { headers });
    const entries = (await history.json()).value ?? [];
    const latest = requestId ? entries.find((entry) => entry.requestId === requestId) : entries[0];
    if (latest && latest.status !== 'Unknown') {
      if (latest.status !== 'Completed') {
        throw new Error(`refresh ${latest.status}: ${latest.serviceExceptionJson ?? ''}`);
      }
      return;
    }
  }
}

const started = performance.now();
const definition = { parts: await collectParts() };
const existing = (await fabric('GET', `/workspaces/${workspaceId}/semanticModels`)).value.find(
  (model) => model.displayName === displayName,
);

let modelId;
let action;
if (existing) {
  modelId = existing.id;
  action = 'updated';
  await fabric('POST', `/workspaces/${workspaceId}/semanticModels/${modelId}/updateDefinition`, {
    definition,
  });
} else {
  action = 'created';
  const created = await fabric('POST', `/workspaces/${workspaceId}/semanticModels`, {
    displayName,
    description: 'Synthetic model for the rayfin-migrate skeleton app (calculated tables only).',
    definition,
  });
  modelId =
    created?.id ??
    (await fabric('GET', `/workspaces/${workspaceId}/semanticModels`)).value.find(
      (model) => model.displayName === displayName,
    )?.id;
}
const deployedMs = Math.round(performance.now() - started);

let refreshMs;
if (powerBiToken && modelId) {
  const refreshStarted = performance.now();
  await refresh(modelId);
  refreshMs = Math.round(performance.now() - refreshStarted);
}

console.log(JSON.stringify({ action, displayName, modelId, deployedMs, refreshMs }));
