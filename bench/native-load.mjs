import { randomBytes } from 'node:crypto';
import { readdir, readFile } from 'node:fs/promises';
import { join, relative, sep } from 'node:path';
import { performance } from 'node:perf_hooks';

import { NativeVcsClient, frontierOf } from './native-vcs-client.mjs';
import { CONTENTION_WORKLOADS } from './repository-mode.mjs';
import { WRITE_DELTA_FILE_BYTES } from './write-shape.mjs';

export const NATIVE_PROTOCOL = 'native';
export const NATIVE_WORKLOADS = new Set(['warm-fetch', 'incremental-fetch', 'full-clone', 'push-persistence', ...CONTENTION_WORKLOADS]);
export const NATIVE_READ_VIEW = 'public';
const SEED_BATCH_BYTES = 32 * 1024 * 1024;
export const SEED_BATCH_MAX_OPS = 100_000;

export function nativeProtocol(config) {
  return config.protocolLabel === NATIVE_PROTOCOL;
}

export function nativeClient(config, endpoint, fixture, view) {
  return new NativeVcsClient({
    apiUrl: endpoint, token: config.token, owner: fixture.owner, repo: fixture.repo, view, timeoutMs: config.timeoutMs,
  });
}

export async function fixtureFiles(directory) {
  const files = [];
  const walk = async (current) => {
    for (const entry of await readdir(current, { withFileTypes: true })) {
      if (entry.name === '.git') continue;
      const path = join(current, entry.name);
      if (entry.isDirectory()) await walk(path);
      else if (entry.isFile()) files.push({ path: `/${relative(directory, path).split(sep).join('/')}`, bytes: await readFile(path) });
    }
  };
  await walk(directory);
  return files.sort((left, right) => (left.path < right.path ? -1 : left.path > right.path ? 1 : 0));
}

export function seedBatches(files, limit = SEED_BATCH_BYTES, maxOps = SEED_BATCH_MAX_OPS) {
  const batches = [];
  let current = [];
  let bytes = 0;
  for (const file of files) {
    if (current.length && (current.length >= maxOps || bytes + file.bytes.length > limit)) {
      batches.push(current);
      current = [];
      bytes = 0;
    }
    current.push(file);
    bytes += file.bytes.length;
  }
  if (current.length) batches.push(current);
  return batches;
}

export async function seedNativeFixture(config, endpoint, fixture, writeView) {
  const writer = nativeClient(config, endpoint, fixture, writeView);
  const batches = seedBatches(await fixtureFiles(fixture.dir));
  for (const [index, changes] of batches.entries()) {
    await expectPushed(writer.push({ changes, message: `Seed native fixture ${index + 1}/${batches.length}` }));
  }
  for (let sequence = 2; sequence <= fixture.historyDepth; sequence += 1) {
    await expectPushed(writer.push({ changes: [{ path: '/history.txt', bytes: `${sequence}\n` }], message: `History ${sequence}` }));
  }
  fixture.native = { writeView, readView: NATIVE_READ_VIEW };
  return fixture;
}

async function expectPushed(pending) {
  const result = await pending;
  if (!result.ok) throw new Error(result.error || 'native seed push failed');
  return result;
}

export async function createNativeFetchClients(config, fixtures, count, endpointFor) {
  const clients = [];
  for (let index = 0; index < count; index += 1) {
    const fixture = fixtures[index % fixtures.length];
    const client = nativeClient(config, endpointFor(fixture), fixture, NATIVE_READ_VIEW);
    const opened = await client.open();
    if (!opened.ok) throw new Error(opened.error || 'native fetch client open failed');
    clients.push({ fixture, frontier: frontierOf(opened.json), native: true });
  }
  return clients;
}

export function nativeUpdateChanges(fixture, config, marker) {
  const changes = [{ path: '/load-update.txt', bytes: Buffer.from(`${marker}\n`) }];
  for (let offset = 0, index = 0; offset < fixture.writeDeltaBytes; offset += WRITE_DELTA_FILE_BYTES, index += 1) {
    const size = Math.min(WRITE_DELTA_FILE_BYTES, fixture.writeDeltaBytes - offset);
    changes.push({ path: `/load-delta/${String(index).padStart(4, '0')}.bin`, bytes: randomBytes(size) });
  }
  if (fixture.changedFileCount > 1) {
    const content = Buffer.alloc(config.changedFileBytes, 'x');
    Buffer.from(`scope-load-update:${fixture.update}\n`).copy(content, 0, 0, content.length);
    for (let index = 0; index < fixture.changedFileCount - 1; index += 1) {
      changes.push({ path: `/load-files/${String(index).padStart(6, '0')}.txt`, bytes: content });
    }
  }
  if (fixture.landingFileBytes > 0) {
    const content = Buffer.alloc(fixture.landingFileBytes, 'x');
    Buffer.from(`<p>Scope load-test README update ${fixture.update}</p>\n`).copy(content, 0, 0, content.length);
    changes.push({ path: '/README.html', bytes: content });
  }
  return changes;
}

export function nativeSample(result, extra = {}) {
  const {
    json: _json,
    text: _text,
    prepare: _prepare,
    delivered: _delivered,
    deltas: _deltas,
    frontier: _frontier,
    ...sample
  } = result;
  return { ...sample, ...extra };
}

export async function nativePush(config, endpoint, fixture, iteration, scheduledAt = performance.now()) {
  fixture.update += 1;
  const marker = `${fixture.update}:${iteration}:${Date.now()}`;
  const changes = nativeUpdateChanges(fixture, config, marker);
  const logicalBytes = changes.reduce((total, change) => total + change.bytes.length, 0);
  const client = nativeClient(config, endpoint, fixture, fixture.native.writeView);
  let result;
  try { result = await client.push({ changes, message: `Load update ${fixture.update}` }, scheduledAt); }
  catch (error) {
    const durationMs = performance.now() - scheduledAt;
    result = { ok: false, status: null, bytes: 0, durationMs, completionMs: durationMs, ttfbMs: durationMs, error: error.message };
  }
  return nativeSample(result, {
    historyDepth: fixture.historyDepth, logicalBytes, writeDeltaBytes: fixture.writeDeltaBytes,
    landingFileBytes: fixture.landingFileBytes, byteSource: 'native-request-and-response',
    ...(fixture.changedFileCount > 0 ? { changedFileCount: fixture.changedFileCount } : {}),
    marker,
  });
}

export async function nativeSync(config, endpoint, pair, scheduledAt = performance.now(), expectDelta = false) {
  const client = nativeClient(config, endpoint, pair.fixture, NATIVE_READ_VIEW);
  const result = await client.syncAll({ frontier: pair.frontier, includeObjects: true }, scheduledAt);
  let logicalBytes = 0;
  let error = result.ok ? null : result.error;
  if (result.ok) {
    for (const bytes of result.delivered.values()) logicalBytes += bytes.length;
    const deltas = Object.values(result.deltas || {}).reduce((total, list) => total + list.length, 0);
    if (expectDelta && deltas === 0) error = 'native sync returned no delta after a push';
    if (!error) pair.frontier = { ...pair.frontier, ...result.frontier };
  }
  const durationMs = performance.now() - scheduledAt;
  return nativeSample(result, {
    ok: !error, error, durationMs, completionMs: durationMs, syncMs: durationMs, logicalBytes,
    historyDepth: pair.fixture.historyDepth, byteSource: 'native-request-and-response',
  });
}

export async function nativeClone(config, endpoint, fixture, scheduledAt = performance.now()) {
  const client = nativeClient(config, endpoint, fixture, NATIVE_READ_VIEW);
  let result;
  try { result = await client.clone(scheduledAt); }
  catch (error) {
    const durationMs = performance.now() - scheduledAt;
    result = { ok: false, status: null, bytes: 0, durationMs, completionMs: durationMs, ttfbMs: durationMs, error: error.message };
  }
  return nativeSample(result, {
    cloneMs: result.durationMs, logicalBytes: fixture.logicalBytes, historyDepth: fixture.historyDepth, byteSource: 'native-request-and-response',
  });
}

export function nativeOperationFor(name, context, helpers) {
  const { config } = context;
  const { endpointFor, routeKey, withResource, pairs, writes, read } = helpers;
  if (name === 'warm-fetch') return (worker, iteration, scheduledAt) => withResource(
    pairs,
    (pair) => nativeSync(config, endpointFor(config, pair.fixture, routeKey(worker, iteration)), pair, scheduledAt),
  );
  if (name === 'incremental-fetch') return (worker, iteration, scheduledAt = performance.now()) => withResource(writes, async (fixture) => {
    const key = routeKey(worker, iteration);
    const pair = context.fetchClients.find((client) => client.fixture === fixture);
    if (!pair) throw new Error(`missing native fetch client for ${fixture.owner}/${fixture.repo}`);
    const pushed = await nativePush(config, endpointFor(config, fixture, `${key}:push`), fixture, iteration, scheduledAt);
    if (!pushed.ok) return pushed;
    const syncStarted = performance.now();
    const result = await nativeSync(config, endpointFor(config, fixture, `${key}:fetch`), pair, syncStarted, true);
    const durationMs = performance.now() - scheduledAt;
    return { ...result, durationMs, completionMs: durationMs, ttfbMs: pushed.ttfbMs, pushMs: pushed.durationMs };
  });
  if (name === 'full-clone') return (worker, iteration, scheduledAt) => {
    const fixture = read();
    return nativeClone(config, endpointFor(config, fixture, routeKey(worker, iteration)), fixture, scheduledAt);
  };
  if (name === 'push-persistence') return (worker, iteration, scheduledAt) => withResource(
    writes,
    (fixture) => nativePush(config, endpointFor(config, fixture, routeKey(worker, iteration)), fixture, iteration, scheduledAt),
  );
  return null;
}
