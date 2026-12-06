import { randomBytes } from 'node:crypto';
import { performance } from 'node:perf_hooks';

import { agentBranchName, seedFilePath } from './agent-fixtures.mjs';
import { latencySummary, stageRow } from './agent-load-report.mjs';
import { NativeVcsClient, frontierOf } from './native-vcs-client.mjs';
import { decodeWireObject } from './native-vcs-objects.mjs';
import { seedBatches } from './native-load.mjs';

export const NATIVE_READ_VIEW = 'public';
const NATIVE_TIMEOUT_MS = 300_000;
const PUSH_ATTEMPTS = 8;

export function nativeAgentClient(config, repository, view = repository.view) {
  return new NativeVcsClient({
    apiUrl: config.apiUrl, token: config.token, owner: repository.owner, repo: repository.name, view, timeoutMs: NATIVE_TIMEOUT_MS,
  });
}

export function agentFilePath(name, commit) {
  return `/agents/${name}/f-${commit}.bin`;
}

export async function seedNativeMain(config, repository, { existing = false } = {}) {
  const writer = nativeAgentClient(config, repository);
  const files = existing ? [] : Array.from({ length: config.seedFiles }, (_, index) => ({
    path: `/${seedFilePath(index, config.seedFiles)}`, bytes: randomBytes(config.seedFileBytes),
  }));
  const started = performance.now();
  for (const changes of seedBatches(files)) {
    const result = await writer.push({ changes, message: 'Seed' });
    if (!result.ok) throw new Error(result.error || 'native seed failed');
  }
  const opened = await nativeAgentClient(config, repository, NATIVE_READ_VIEW).open();
  if (!opened.ok) throw new Error(opened.error || 'native open failed');
  repository.nativeFrontier = frontierOf(opened.json);
  return { files: files.length, fileBytes: config.seedFileBytes, pushMs: Math.round(performance.now() - started), frontier: repository.nativeFrontier };
}

export function prepareNativeAgents(config, repository) {
  return Array.from({ length: config.agents }, (_, index) => ({
    index, name: agentBranchName(config.runLabel, index), next: 0, commits: Array.from({ length: config.commits }),
    frontier: { ...(repository.nativeFrontier || {}) },
  }));
}

export async function nativePushNext(config, repository, agent, attempts = PUSH_ATTEMPTS) {
  const started = performance.now();
  const baseFrontier = { ...agent.frontier };
  const changes = [{ path: agentFilePath(agent.name, agent.next), bytes: randomBytes(config.deltaBytes) }];
  const client = nativeAgentClient(config, repository);
  let result;
  let conflictRetries = 0;
  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    result = await client.push({ changes, message: `${agent.name} change ${agent.next}` }, started);
    if (result.ok || result.status !== 409 || attempt === attempts) break;
    conflictRetries += 1;
    await new Promise((resolveRetry) => setTimeout(resolveRetry, Math.random() * 10 * attempt));
  }
  const durationMs = performance.now() - started;
  if (!result.ok) return { ok: false, durationMs, error: result.error, conflictRetries };
  agent.next += 1;
  agent.frontier = { ...agent.frontier, ...result.json.frontier };
  return { ok: true, durationMs, changeId: result.json.change_id, path: changes[0].path, baseFrontier, firstAttemptMs: started, conflictRetries };
}

async function findSlabObject(client, slabs, objectId, started) {
  for (const slab of slabs || []) {
    const fetched = await client.getSlab(slab.zone, slab.slab_id, started);
    if (!fetched.ok) return { error: fetched.error || `slab ${slab.slab_id} fetch failed` };
    const object = (fetched.json.objects || []).find(({ id }) => id === objectId);
    if (object) return { object };
  }
  return {};
}

async function verifyDeliveredPayload(client, json, push, started) {
  const op = Object.values(json.deltas || {}).flat()
    .filter((delta) => delta.change_id === push.changeId)
    .flatMap((delta) => delta.ops)
    .find((candidate) => candidate.path === push.path);
  if (!op) return { error: `stale sync: change ${push.changeId} for ${push.path} was not returned`, fetchedAt: performance.now() };
  if (op.op !== 'upsert') return { error: `sync returned a ${op.op} for ${push.path}, not its pushed content`, fetchedAt: performance.now() };
  const inline = (json.objects || []).find(({ id }) => id === op.object_id);
  const { object = inline, error } = inline ? {} : await findSlabObject(client, json.published_slabs, op.object_id, started);
  const fetchedAt = performance.now();
  if (error) return { error, fetchedAt };
  if (!object) return { error: `sync did not deliver object ${op.object_id} for ${push.path}`, fetchedAt };
  try {
    decodeWireObject(object, true);
  } catch (decodeError) {
    return { error: decodeError.message, fetchedAt };
  }
  return { error: null, fetchedAt };
}

export async function nativeFetchAndVerify(config, repository, push) {
  const started = performance.now();
  const client = nativeAgentClient(config, repository, NATIVE_READ_VIEW);
  const result = await client.sync({ frontier: push.baseFrontier, includeObjects: true }, started);
  const delivery = result.ok
    ? await verifyDeliveredPayload(client, result.json, push, started)
    : { error: result.error, fetchedAt: performance.now() };
  const verifiedMs = performance.now();
  const { error, fetchedAt } = delivery;
  return {
    fetch: { ok: !error, durationMs: fetchedAt - started, ...(error && { error }) },
    pushToFetch: { ok: !error, durationMs: verifiedMs - push.firstAttemptMs, ...(error && { error }) },
  };
}

export async function runNativePushStages(context, repository, agents, report, { record, sleep, pauseMs }) {
  const { config } = context;
  for (const [position, concurrency] of config.stages.entries()) {
    if (context.interrupted) break;
    const samples = [];
    const readerRuns = [];
    const startedAt = new Date().toISOString();
    const started = performance.now();
    const deadline = started + config.stageSeconds * 1000;
    const active = [...agents].sort((left, right) => (left.next - right.next) || (left.index - right.index)).slice(0, concurrency);
    await Promise.all(active.map(async (agent) => {
      while (performance.now() < deadline && agent.next < agent.commits.length && !context.interrupted) {
        const result = await nativePushNext(config, repository, agent);
        samples.push(result);
        if (result.ok) {
          for (let reader = 0; reader < config.fetchesPerPush; reader += 1) {
            readerRuns.push(nativeFetchAndVerify(config, repository, result));
          }
        }
      }
    }));
    const wallSeconds = (performance.now() - started) / 1000;
    const readerSamples = await Promise.all(readerRuns);
    record(report, {
      ...stageRow({ mode: 'push', concurrency, samples, wallSeconds, startedAt, completedAt: new Date().toISOString() }),
      protocol: 'native', fetchesPerPush: config.fetchesPerPush,
      conflictRetries: samples.reduce((total, sample) => total + (sample.conflictRetries || 0), 0),
      ...(config.fetchesPerPush > 0 && {
        pushToFetch: latencySummary(readerSamples.map((entry) => entry.pushToFetch)),
        fetch: latencySummary(readerSamples.map((entry) => entry.fetch)),
      }),
      exhaustedAgents: active.filter((agent) => agent.next >= agent.commits.length).length,
    });
    if (position < config.stages.length - 1) await sleep(pauseMs);
  }
}

export function nativeMergeChanges(config, agent) {
  return agent.commits.map((_, commit) => ({ path: agentFilePath(agent.name, commit), bytes: randomBytes(config.deltaBytes) }));
}

export async function runNativeMergeStages(context, repository, agents, report, { record, mapConcurrent, batchSize }) {
  const { config } = context;
  const writer = nativeAgentClient(config, repository);
  const prepared = agents.map((agent) => ({ agent, changes: nativeMergeChanges(config, agent) }));
  report.preparation = { ...report.preparation, protocol: 'native', mergeRequests: prepared.length };
  let cursor = 0;
  for (const concurrency of config.stages) {
    if (context.interrupted) break;
    const batch = prepared.slice(cursor, cursor + batchSize(config.mergesPerStage, concurrency));
    cursor += batch.length;
    const samples = [];
    const startedAt = new Date().toISOString();
    const started = performance.now();
    await mapConcurrent(batch, concurrency, async ({ agent, changes }) => {
      const operationStarted = performance.now();
      const result = await writer.mergeChanges({
        changes, message: `Merge ${agent.name}`, baseZoneSeqs: agent.frontier,
      }, operationStarted);
      const durationMs = performance.now() - operationStarted;
      const conflicts = result.json?.conflicts?.length || 0;
      const ok = result.ok && conflicts === 0 && Boolean(result.json?.change_id);
      samples.push({ ok, durationMs, ...(!ok && { error: result.error || `merge reported ${conflicts} conflict(s)` }) });
    });
    record(report, {
      ...stageRow({ mode: 'merge', concurrency, samples, wallSeconds: (performance.now() - started) / 1000, startedAt, completedAt: new Date().toISOString() }),
      protocol: 'native',
    });
  }
}
