import assert from 'node:assert/strict';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { fileURLToPath } from 'node:url';

import { configuration as agentConfiguration } from './agent-load-config.mjs';
import {
  nativeFetchAndVerify, nativePushNext, prepareNativeAgents, runNativeMergeStages, seedNativeMain,
} from './agent-native.mjs';
import { apiPermitLimits, DEFAULT_API_PERMIT_LIMITS } from './load-config.mjs';
import {
  createNativeFetchClients, fixtureFiles, nativeOperationFor, nativeProtocol, nativeSync, nativeUpdateChanges, seedBatches,
  seedNativeFixture,
} from './native-load.mjs';
import { NativeVcsClient, objectBatches } from './native-vcs-client.mjs';
import { OBJECT_FRAMES_VERSION_V2, blobId, decodeObjectFrames, encodeObjectFrames } from './native-vcs-objects.mjs';
import { NativeVcsStub } from './native-vcs-stub.mjs';
import { apiReadPath } from './railway-load.mjs';

const ROOT = join(dirname(fileURLToPath(import.meta.url)), '..');

test('API read workloads use routes the API serves, including repository history', async () => {
  const fixture = { owner: 'acme corp', repo: 'demo' };
  assert.equal(apiReadPath('history-read', fixture), '/v1/repos/acme%20corp/demo/history?view=public');
  assert.equal(apiReadPath('blob-read', fixture), '/v1/repos/acme%20corp/demo/files/content?path=load-update.txt');
  assert.throws(() => apiReadPath('commit-read', fixture), /unsupported/);
  const routes = await readFile(join(ROOT, 'crates/scope-api-contract/src/routes.rs'), 'utf8');
  assert.match(routes, /REPO_HISTORY = "\/v1\/repos\/\{owner\}\/\{repo\}\/history"/);
  assert.doesNotMatch(routes, /\/v1\/repos\/\{owner\}\/\{repo\}\/commits"/);
});

test('default API permit labels match the server runtime budget defaults', async () => {
  const source = await readFile(join(ROOT, 'api/src/runtime_budgets.rs'), 'utf8');
  const constant = (name) => Number(new RegExp(`const DEFAULT_${name}_CONCURRENCY: usize = (\\d+);`).exec(source)?.[1]);
  assert.deepEqual(DEFAULT_API_PERMIT_LIMITS, {
    receivePack: constant('RECEIVE_PACK'),
    uploadPack: constant('UPLOAD_PACK'),
    gitMaterialization: constant('GIT_MATERIALIZATION'),
    gitRead: constant('GIT_READ'),
    gitSegmentIngest: constant('GIT_SEGMENT_INGEST'),
    objectStore: constant('OBJECT_STORE'),
  });
  assert.deepEqual(apiPermitLimits({}), { ...DEFAULT_API_PERMIT_LIMITS });
  assert.equal(apiPermitLimits({ SCOPE_BENCH_GIT_READ_CONCURRENCY: '3' }).gitRead, 3);
});

test('native protocol selection follows the protocol label', () => {
  assert.equal(nativeProtocol({ protocolLabel: 'native' }), true);
  assert.equal(nativeProtocol({ protocolLabel: 'current' }), false);
  const required = { SCOPE_BENCH_API_URL: 'http://localhost:1', SCOPE_BENCH_AUTH_TOKEN: 't' };
  assert.equal(agentConfiguration(required).protocol, 'current');
  assert.equal(agentConfiguration({ ...required, SCOPE_LOAD_PROTOCOL_LABEL: 'native' }).protocol, 'native');
  assert.equal(agentConfiguration({ ...required, SCOPE_AGENT_PROTOCOL: 'native' }).protocol, 'native');
  assert.throws(() => agentConfiguration({ ...required, SCOPE_AGENT_PROTOCOL: 'svn' }), /SCOPE_AGENT_PROTOCOL/);
});

test('native seed batches stay under the upload cap and mirror Git update shapes', () => {
  const files = [10, 20, 30, 5].map((size, index) => ({ path: `/f${index}`, bytes: Buffer.alloc(size) }));
  assert.deepEqual(seedBatches(files, 30).map((batch) => batch.map(({ path }) => path)), [['/f0', '/f1'], ['/f2'], ['/f3']]);
  assert.deepEqual(seedBatches(files, 1024, 2).map((batch) => batch.map(({ path }) => path)), [['/f0', '/f1'], ['/f2', '/f3']]);
  const fixture = { writeDeltaBytes: 5, changedFileCount: 3, landingFileBytes: 64, update: 7 };
  const changes = nativeUpdateChanges(fixture, { changedFileBytes: 32 }, 'marker');
  assert.deepEqual(changes.map(({ path }) => path), [
    '/load-update.txt', '/load-delta/0000.bin', '/load-files/000000.txt', '/load-files/000001.txt', '/README.html',
  ]);
  assert.equal(changes[1].bytes.length, 5);
  assert.match(changes[2].bytes.toString(), /^scope-load-update:7\n/);
  assert.match(changes[4].bytes.toString(), /^<p>Scope load-test README update 7<\/p>/);
});

test('native railway workloads seed, push, sync, and clone with verified objects', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  const dir = await mkdtemp(join(tmpdir(), 'scope-native-load-'));
  context.after(async () => { await stub.close(); await rm(dir, { recursive: true, force: true }); });
  await mkdir(join(dir, 'fixture'), { recursive: true });
  await mkdir(join(dir, '.git'), { recursive: true });
  await writeFile(join(dir, '.git', 'HEAD'), 'ignored');
  await writeFile(join(dir, 'fixture', '0000.bin'), Buffer.alloc(300 * 1024, 7));
  await writeFile(join(dir, 'load-update.txt'), 'seed\n');
  assert.deepEqual((await fixtureFiles(dir)).map(({ path }) => path), ['/fixture/0000.bin', '/load-update.txt']);
  const config = { token: 'owner-token', timeoutMs: 10_000, changedFileBytes: 16, protocolLabel: 'native' };
  const fixture = {
    owner: 'acme', repo: 'demo', dir, historyDepth: 3, logicalBytes: 300 * 1024,
    writeDeltaBytes: 1024, landingFileBytes: 0, changedFileCount: 0, update: 0,
  };
  await seedNativeFixture(config, apiUrl, fixture, 'private');
  assert.equal(stub.zones.public.seq, 3);
  const fetchClients = await createNativeFetchClients(config, [fixture], 1, () => apiUrl);
  assert.deepEqual(fetchClients[0].frontier, { public: 3 });
  const pool = [...fetchClients];
  const writes = [fixture];
  const helpers = {
    endpointFor: () => apiUrl,
    routeKey: (worker, iteration) => `${worker}:${iteration}`,
    withResource: async (items, operation) => operation(items === 'pairs' ? pool[0] : writes[0]),
    pairs: 'pairs', writes: 'writes', read: () => fixture,
  };
  const workloadContext = { config, fetchClients };
  const run = (name) => nativeOperationFor(name, workloadContext, helpers)(0, 1, performance.now());
  const warm = await run('warm-fetch');
  assert.equal(warm.ok, true, warm.error);
  assert.equal(warm.logicalBytes, 0);
  assert.equal(warm.json, undefined);
  const incremental = await run('incremental-fetch');
  assert.equal(incremental.ok, true, incremental.error);
  assert.ok(incremental.logicalBytes >= 1024);
  assert.deepEqual(fetchClients[0].frontier, { public: 4 });
  const pushed = await run('push-persistence');
  assert.equal(pushed.ok, true, pushed.error);
  assert.match(pushed.marker, /^2:1:/);
  const cloned = await run('full-clone');
  assert.equal(cloned.ok, true, cloned.error);
  assert.ok(cloned.objects >= 1);
  assert.equal(nativeOperationFor('code-read', workloadContext, helpers), null);
});

test('native agent pushes are fetched by change id and merges land without conflicts', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const config = {
    apiUrl, token: 'owner-token', seedFiles: 2, seedFileBytes: 64, agents: 2, commits: 2, deltaBytes: 32,
    runLabel: 'native-test', stages: [1, 2], mergesPerStage: 1,
  };
  const repository = { owner: 'acme', name: 'demo', view: 'private' };
  const seed = await seedNativeMain(config, repository);
  assert.deepEqual(seed.frontier, { public: 1 });
  const agents = prepareNativeAgents(config, repository);
  const push = await nativePushNext(config, repository, agents[0]);
  assert.equal(push.ok, true, push.error);
  const fetched = await nativeFetchAndVerify(config, repository, push);
  assert.equal(fetched.fetch.ok, true, fetched.fetch.error);
  assert.equal(fetched.pushToFetch.ok, true);
  const missing = await nativeFetchAndVerify(config, repository, { ...push, changeId: 'ffff' });
  assert.match(missing.fetch.error, /stale sync/);
  const rows = [];
  const report = { preparation: {} };
  const mapConcurrent = async (items, _concurrency, operation) => { for (const item of items) await operation(item); };
  await runNativeMergeStages({ config, interrupted: false }, repository, agents, report, {
    record: (_report, row) => rows.push(row), mapConcurrent, batchSize: (perStage, concurrency) => Math.max(perStage, concurrency),
  });
  assert.deepEqual(rows.map(({ mode, concurrency, ok, operations }) => [mode, concurrency, ok, operations]), [['merge', 1, 1, 1], ['merge', 2, 1, 1]]);
});

test('native agent fetch verification checks inline and slab payload bytes', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const repository = { owner: 'acme', name: 'demo', view: 'private' };
  const baseConfig = { apiUrl, token: 'owner-token', agents: 2, commits: 1, runLabel: 'payload' };
  const [inlineAgent, slabAgent] = prepareNativeAgents(baseConfig, repository);
  const inlinePush = await nativePushNext({ ...baseConfig, deltaBytes: 32 }, repository, inlineAgent);
  assert.equal(inlinePush.ok, true, inlinePush.error);
  const slabPush = await nativePushNext({ ...baseConfig, deltaBytes: 300 * 1024 }, repository, slabAgent);
  assert.equal(slabPush.ok, true, slabPush.error);
  assert.ok(stub.slabs.size >= 1);
  for (const push of [inlinePush, slabPush]) {
    const verified = await nativeFetchAndVerify(baseConfig, repository, push);
    assert.equal(verified.fetch.ok, true, verified.fetch.error);
  }
  const slabFetch = await nativeFetchAndVerify(baseConfig, repository, slabPush);
  assert.ok(slabFetch.fetch.bytes > 300 * 1024);
  const sync = stub.sync.bind(stub);
  stub.sync = (view, input) => ({ ...sync(view, input), objects: [], published_slabs: [] });
  const before = stub.requests.filter(({ action }) => action === 'objects').length;
  for (const push of [inlinePush, slabPush]) {
    const fallback = await nativeFetchAndVerify(baseConfig, repository, push);
    assert.equal(fallback.fetch.ok, true, fallback.fetch.error);
  }
  assert.equal(stub.requests.filter(({ action }) => action === 'objects').length, before + 2);
  stub.objects = () => encodeObjectFrames([]);
  for (const push of [inlinePush, slabPush]) {
    const missing = await nativeFetchAndVerify(baseConfig, repository, push);
    assert.equal(missing.fetch.ok, false);
    assert.match(missing.fetch.error, /did not deliver object [0-9a-f]{64}/);
  }
  stub.sync = (view, input) => {
    const response = sync(view, input);
    const objects = (response.objects || []).map((object) => ({ ...object, bytes: Buffer.from('tampered').toString('base64') }));
    return { ...response, objects };
  };
  const tampered = await nativeFetchAndVerify(baseConfig, repository, inlinePush);
  assert.match(tampered.fetch.error, /does not match its content/);
});

test('native agent pushes re-prepare after a zone moved under their ticket', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const config = { apiUrl, token: 'owner-token', agents: 1, commits: 1, deltaBytes: 8, runLabel: 'retry' };
  const repository = { owner: 'acme', name: 'demo', view: 'private' };
  const [agent] = prepareNativeAgents(config, repository);
  const apply = stub.apply.bind(stub);
  let raced = false;
  stub.apply = (view, user, input) => {
    if (!raced) {
      raced = true;
      stub.merge(view, user, { request_ops: [{ op: 'delete', path: '/elsewhere.txt' }], message: 'race' });
    }
    return apply(view, user, input);
  };
  const push = await nativePushNext(config, repository, agent);
  assert.equal(push.ok, true, push.error);
  assert.equal(push.conflictRetries, 1);
  assert.equal(agent.next, 1);
});

test('native clone fetches inline-only objects and fails when a manifest object is missing', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const client = new NativeVcsClient({ apiUrl, token: 'owner-token', owner: 'acme', repo: 'demo', view: 'private' });
  const pushed = await client.push({ changes: [{ path: '/note.txt', bytes: 'hello' }], message: 'inline' });
  assert.equal(pushed.ok, true, pushed.error);
  assert.equal(stub.slabs.size, 0);
  const cloned = await client.clone();
  assert.equal(cloned.ok, true, cloned.error);
  assert.equal(cloned.objects, 1);
  assert.equal(cloned.logicalBytes, 5);
  assert.equal(cloned.objectBatches, 1);
  assert.deepEqual(stub.requests.slice(-2).map(({ action }) => action), ['open', 'objects']);
  stub.objects = () => encodeObjectFrames([]);
  const incomplete = await client.clone();
  assert.equal(incomplete.ok, false);
  assert.equal(incomplete.stage, 'clone');
  assert.match(incomplete.error, /did not provide object [0-9a-f]{64} for \/note\.txt/);
});

test('native clone and fetch read compressed v2 frames with exact wire byte accounting', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const client = new NativeVcsClient({ apiUrl, token: 'owner-token', owner: 'acme', repo: 'demo', view: 'private' });
  const big = Buffer.alloc(300 * 1024, 9);
  const pushed = await client.push({ changes: [{ path: '/big.bin', bytes: big }, { path: '/secret/k.txt', bytes: 'k' }], message: 'slab' });
  assert.equal(pushed.ok, true, pushed.error);
  const opened = await client.open({ includeHistory: true });
  const slab = opened.json.published_slabs.find(({ zone }) => zone === 'public');
  const fetched = await client.getSlab(slab.zone, slab.slab_id);
  assert.equal(fetched.ok, true, fetched.error);
  assert.equal(fetched.bytes, fetched.body.byteLength);
  assert.equal(fetched.bytes, encodeObjectFrames([{ id: blobId(big), bytes: big }], OBJECT_FRAMES_VERSION_V2).length);
  const cloned = await client.withView('public').clone();
  assert.equal(cloned.ok, true, cloned.error);
  assert.equal(cloned.logicalBytes, big.length);
  assert.ok(cloned.bytes < big.length / 10, String(cloned.bytes));
  const hidden = await client.withView('public').getObjects([blobId('k'), blobId(big)]);
  assert.deepEqual(hidden.objects.map(({ id }) => id), [blobId(big)]);
});

test('native want-lists batch by id count and byte budget', async (context) => {
  const ids = Array.from({ length: 4097 }, (_, index) => blobId(String(index)));
  assert.deepEqual(objectBatches(ids).map((batch) => batch.length), [4096, 1]);
  const sizes = new Map(ids.slice(0, 3).map((id) => [id, 40]));
  assert.deepEqual(objectBatches(ids.slice(0, 3), sizes, 4096, 100).map((batch) => batch.length), [2, 1]);
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const client = new NativeVcsClient({ apiUrl, token: 'member-token', owner: 'acme', repo: 'demo', view: 'public' });
  const fetched = await client.getObjects(ids);
  assert.equal(fetched.ok, true, fetched.error);
  assert.equal(fetched.batches, 2);
  assert.equal(fetched.objects.length, 0);
  assert.equal(fetched.bytes, 20);
});

test('native open rejects an unexpected protocol version', async (context) => {
  const stub = new NativeVcsStub({ protocolVersion: 2 });
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const client = new NativeVcsClient({ apiUrl, token: 'owner-token', owner: 'acme', repo: 'demo', view: 'private' });
  const cloned = await client.clone();
  assert.equal(cloned.ok, false);
  assert.equal(cloned.stage, 'open');
  assert.match(cloned.error, /unsupported native protocol version 2/);
});

test('native sync fails without advancing the frontier when the /objects fallback is incomplete', async (context) => {
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const config = { token: 'owner-token', timeoutMs: 10_000 };
  const fixture = { owner: 'acme', repo: 'demo', historyDepth: 1 };
  const writer = new NativeVcsClient({ apiUrl, token: 'owner-token', owner: 'acme', repo: 'demo', view: 'public' });
  const files = [{ path: '/a.txt', bytes: Buffer.from('alpha\n') }, { path: '/b.txt', bytes: Buffer.from('beta\n') }];
  const pushed = await writer.push({ changes: files, message: 'Seed' });
  assert.equal(pushed.ok, true, pushed.error);
  const sync = stub.sync.bind(stub);
  stub.sync = (view, input) => ({ ...sync(view, input), objects: [], published_slabs: [] });
  const objects = stub.objects.bind(stub);
  const requested = [];
  stub.objects = (view, input) => {
    requested.push(...input.object_ids);
    return encodeObjectFrames(decodeObjectFrames(objects(view, input)).filter(({ id }) => id === blobId(files[0].bytes)));
  };
  const pair = { fixture, frontier: { public: 0 } };
  const partial = await nativeSync(config, apiUrl, pair, performance.now(), true);
  assert.equal(partial.ok, false);
  assert.match(partial.error, new RegExp(`did not deliver object ${blobId(files[1].bytes)} \\(1 missing\\)`));
  assert.deepEqual(pair.frontier, { public: 0 });
  assert.deepEqual(new Set(requested), new Set(files.map(({ bytes }) => blobId(bytes))));
  stub.objects = objects;
  const complete = await nativeSync(config, apiUrl, pair, performance.now(), true);
  assert.equal(complete.ok, true, complete.error);
  assert.deepEqual(pair.frontier, { public: 1 });
});

test('nativeSync and nativeFetchAndVerify follow paginated has_more sync responses', async (context) => {
  const { nativeFetchAndVerify } = await import('./agent-native.mjs');
  const stub = new NativeVcsStub();
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const writer = new NativeVcsClient({ apiUrl, token: 'owner-token', owner: 'acme', repo: 'demo', view: 'public' });
  const first = await writer.push({ changes: [{ path: '/p1.txt', bytes: Buffer.from('one\n') }], message: 'One' });
  const second = await writer.push({ changes: [{ path: '/p2.txt', bytes: Buffer.from('two\n') }], message: 'Two' });
  assert.equal(first.ok && second.ok, true);

  const originalSync = stub.sync.bind(stub);
  let pagesServed = 0;
  stub.sync = (view, input) => {
    pagesServed += 1;
    const full = originalSync(view, input);
    const list = full.deltas.public || [];
    if (list.length <= 1) return { ...full, has_more: false };
    const headDelta = list[0];
    const headIds = new Set(headDelta.ops.filter((op) => op.op === 'upsert').map((op) => op.object_id));
    return {
      ...full,
      frontier: { ...full.frontier, public: headDelta.zone_seq },
      deltas: { public: [headDelta] },
      objects: full.objects.filter((object) => headIds.has(object.id)),
      has_more: true,
    };
  };

  const config = { apiUrl, token: 'owner-token', timeoutMs: 10_000 };
  const repository = { owner: 'acme', repo: 'demo', name: 'demo', historyDepth: 2 };
  const pair = { fixture: repository, frontier: { public: 0 } };
  const synced = await nativeSync(config, apiUrl, pair, performance.now(), true);
  assert.equal(synced.ok, true, synced.error);
  assert.deepEqual(pair.frontier, { public: 2 });
  assert.equal(pagesServed, 2);
  assert.equal('delivered' in synced, false);
  assert.equal('deltas' in synced, false);
  assert.equal('frontier' in synced, false);

  pagesServed = 0;
  const verified = await nativeFetchAndVerify(config, repository, {
    changeId: second.json.change_id,
    path: '/p2.txt',
    baseFrontier: { public: 0 },
    firstAttemptMs: performance.now(),
  });
  assert.equal(verified.fetch.ok, true, verified.fetch.error);
  assert.equal(verified.pushToFetch.ok, true, verified.pushToFetch.error);
  assert.equal(pagesServed, 2);
});
