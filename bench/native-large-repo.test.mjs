import assert from 'node:assert/strict';
import test from 'node:test';

import {
  LARGE_REPO_PROFILES, PUSH_BATCH_MAX_OPS, configuration, largeRepoBatches, largeRepoFile, largeRepoProfile,
  runLargeRepo,
} from './native-large-repo.mjs';
import { NativeVcsClient, assembleOpenPages, openPaths } from './native-vcs-client.mjs';
import { chunkedManifestRoot, encodeManifest, manifestId } from './native-vcs-objects.mjs';
import { NativeVcsStub } from './native-vcs-stub.mjs';

const MIB = 1024 * 1024;

function chunkPages(count, size) {
  const entries = Array.from({ length: count }, (_, i) => ({
    path: `/f${i}.txt`, mode: 0o100644, objectId: 'ab'.repeat(32), sizeBytes: i,
  }));
  const chunks = [];
  for (let start = 0; start < entries.length; start += size) chunks.push(encodeManifest(entries.slice(start, start + size)));
  const root = chunkedManifestRoot(chunks.map((bytes) => manifestId(bytes)));
  const pages = chunks.map((bytes, index) => ({
    protocol_version: 1, repo_id: 'stub', incarnation_id: 'inc', view: 'public', change_id: null,
    zones: [{ zone: 'public', head_seq: 3, manifest_id: root }], inline_manifests: {}, published_slabs: [],
    manifest_chunks: [{ zone: 'public', index, bytes: bytes.toString('base64') }],
  }));
  return { entries, pages };
}

test('large repo profiles, config guards, and batching match scale targets', () => {
  assert.equal(largeRepoProfile({}).files, 50_000);
  assert.equal(largeRepoProfile({ SCOPE_NATIVE_LARGE_PROFILE: 'bytes-100m' }).totalBytes, 100 * MIB);
  const both = largeRepoProfile({ SCOPE_NATIVE_LARGE_PROFILE: 'files-50k-bytes-100m' });
  assert.ok(both.files >= 50_000 && both.totalBytes >= 100 * MIB);
  assert.equal(Object.keys(LARGE_REPO_PROFILES).length, 3);
  assert.throws(() => largeRepoProfile({ SCOPE_NATIVE_LARGE_PROFILE: 'huge' }), /unknown SCOPE_NATIVE_LARGE_PROFILE/);

  const env = { SCOPE_BENCH_AUTH_TOKEN: 'token', SCOPE_NATIVE_LARGE_OWNER: 'acme', SCOPE_NATIVE_LARGE_REPO: 'large' };
  assert.throws(() => configuration({ ...env, SCOPE_BENCH_API_URL: 'https://api.scopevcs.com' }), /refusing/);
  assert.equal(configuration({ ...env, SCOPE_BENCH_API_URL: 'http://127.0.0.1:8080/' }).apiUrl, 'http://127.0.0.1:8080');

  const batches = [...largeRepoBatches(LARGE_REPO_PROFILES['files-50k'])];
  assert.equal(batches.flat().length, 50_000);
  assert.ok(batches.every((batch) => batch.length <= PUSH_BATCH_MAX_OPS));
  assert.deepEqual([...largeRepoBatches({ files: 10, fileBytes: 100, filesPerDirectory: 4 }, 100, 250)].map((b) => b.length), [2, 2, 2, 2, 2]);
  const first = largeRepoFile(LARGE_REPO_PROFILES['files-50k'], 0);
  assert.notDeepEqual(largeRepoFile(LARGE_REPO_PROFILES['files-50k'], 0, 1).bytes, first.bytes);
});

test('large repo runner pages open responses, retries conflicts, and guards cursors', async (context) => {
  const stub = new NativeVcsStub({ openChunkEntries: 4 });
  const apiUrl = await stub.listen();
  context.after(() => stub.close());
  const report = await runLargeRepo({
    apiUrl, token: 'owner-token', owner: 'acme', repo: 'large', view: 'private', timeoutMs: 10_000,
    maxManifestEntries: 4, profile: { name: 'tiny', files: 18, fileBytes: 64, filesPerDirectory: 5, totalBytes: 18 * 64 },
  });
  assert.deepEqual([report.open.files, report.open.pages, report.clone.objects], [18, 5, 18]);
  assert.ok(stub.openPageEntries.every((entries) => entries === 4));

  const conflictStub = new NativeVcsStub({ openChunkEntries: 1, openConflicts: 2 });
  const conflictUrl = await conflictStub.listen();
  context.after(() => conflictStub.close());
  const client = new NativeVcsClient({ apiUrl: conflictUrl, token: 'owner-token', owner: 'acme', repo: 'demo', view: 'private' });
  await client.push({ changes: ['/a.txt', '/b.txt', '/c.txt'].map((path) => ({ path, bytes: `${path}\n` })), message: 'seed' });
  const opened = await client.open();
  assert.equal(opened.ok, true, opened.error);
  assert.equal(opened.pages, 3);
  conflictStub.openConflicts = Infinity;
  assert.match((await client.open()).error, /kept changing.*HTTP 409/);

  const { entries, pages } = chunkPages(5, 2);
  const assembled = assembleOpenPages(pages);
  assert.deepEqual(openPaths(assembled).map(({ path }) => path), entries.map(({ path }) => path));
  assert.equal(assembled.zones[0].manifest_id, manifestId(encodeManifest(entries)));
  assert.throws(() => assembleOpenPages(pages.slice(0, 2)), /do not match the zone root/);
  assert.throws(() => assembleOpenPages([pages[1]]), /out of order/);
  assert.equal(chunkedManifestRoot(['11'.repeat(32), '22'.repeat(32)]), '20b4becb76597253ca757c7e2047ba36d8dde3d768f08d8d8679131c3aecdd3a');

  const replay = (responses) => {
    let calls = 0;
    const fetchImpl = async () => new Response(JSON.stringify(responses[Math.min(calls++, responses.length - 1)]), {
      status: 200, headers: { 'content-type': 'application/json' },
    });
    return new NativeVcsClient({ apiUrl: 'http://stub', owner: 'acme', repo: 'demo', view: 'public', fetchImpl });
  };
  const small = chunkPages(3, 1).pages;
  assert.match((await replay([{ ...small[0], next_manifest_cursor: 'a' }, { ...small[1], next_manifest_cursor: 'b' }, { ...small[2], next_manifest_cursor: 'a' }]).open()).error, /repeated a native manifest page/);
  assert.match((await replay([{ ...small[0], manifest_chunks: [], next_manifest_cursor: 'a' }]).open()).error, /empty native manifest page/);
});
