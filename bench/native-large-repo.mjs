import { mkdir, writeFile } from 'node:fs/promises';
import { join, resolve } from 'node:path';
import { performance } from 'node:perf_hooks';
import { pathToFileURL } from 'node:url';

import { nonEmpty, positiveInteger, required } from './env.mjs';
import { NativeVcsClient, OPEN_PAGE_ENTRIES, frontierOf, openPaths } from './native-vcs-client.mjs';
import { assertSafeTarget } from './target-safety.mjs';

const MIB = 1024 * 1024;

export const LARGE_REPO_PROFILES = Object.freeze({
  'files-50k': Object.freeze({ files: 50_000, fileBytes: 512, filesPerDirectory: 100 }),
  'bytes-100m': Object.freeze({ files: 3_200, fileBytes: 32 * 1024, filesPerDirectory: 100 }),
  'files-50k-bytes-100m': Object.freeze({ files: 50_000, fileBytes: 2_200, filesPerDirectory: 250 }),
});
export const PUSH_BATCH_MAX_OPS = 10_000;
export const PUSH_BATCH_MAX_BYTES = 32 * MIB;

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) await main();

export function largeRepoProfile(env = process.env) {
  const name = nonEmpty('SCOPE_NATIVE_LARGE_PROFILE', 'files-50k', env);
  const base = LARGE_REPO_PROFILES[name];
  if (!base) throw new Error(`unknown SCOPE_NATIVE_LARGE_PROFILE: ${name}`);
  const files = positiveInteger('SCOPE_NATIVE_LARGE_FILES', base.files, env);
  const fileBytes = positiveInteger('SCOPE_NATIVE_LARGE_FILE_BYTES', base.fileBytes, env);
  return { name, files, fileBytes, filesPerDirectory: base.filesPerDirectory, totalBytes: files * fileBytes };
}

export function configuration(env = process.env) {
  const apiUrl = required('SCOPE_BENCH_API_URL', env).replace(/\/$/, '');
  const targetKind = nonEmpty('SCOPE_BENCH_TARGET_KIND', 'loadtest', env);
  assertSafeTarget(apiUrl, targetKind);
  return {
    apiUrl, targetKind,
    token: required('SCOPE_BENCH_AUTH_TOKEN', env),
    owner: required('SCOPE_NATIVE_LARGE_OWNER', env),
    repo: required('SCOPE_NATIVE_LARGE_REPO', env),
    view: nonEmpty('SCOPE_NATIVE_LARGE_VIEW', 'private', env),
    profile: largeRepoProfile(env),
    maxManifestEntries: positiveInteger('SCOPE_NATIVE_LARGE_OPEN_PAGE_ENTRIES', OPEN_PAGE_ENTRIES, env),
    timeoutMs: positiveInteger('SCOPE_NATIVE_LARGE_TIMEOUT_MS', 10 * 60 * 1000, env),
    outputRoot: resolve(env.SCOPE_BENCH_OUTPUT_DIR || '.tmp/bench/native-large-repo'),
  };
}

export function largeRepoPath(profile, index) {
  const directory = String(Math.floor(index / profile.filesPerDirectory)).padStart(4, '0');
  return `/corpus/d${directory}/f${String(index).padStart(6, '0')}.txt`;
}

export function largeRepoFile(profile, index, revision = 0) {
  const path = largeRepoPath(profile, index);
  const bytes = Buffer.alloc(profile.fileBytes, 0x61 + (index % 26));
  Buffer.from(`${path} r${revision}\n`).copy(bytes, 0);
  return { path, bytes };
}

export function* largeRepoBatches(profile, maxOps = PUSH_BATCH_MAX_OPS, maxBytes = PUSH_BATCH_MAX_BYTES) {
  let batch = [];
  let bytes = 0;
  for (let index = 0; index < profile.files; index += 1) {
    if (batch.length && (batch.length >= maxOps || bytes + profile.fileBytes > maxBytes)) {
      yield batch;
      batch = [];
      bytes = 0;
    }
    batch.push(largeRepoFile(profile, index));
    bytes += profile.fileBytes;
  }
  if (batch.length) yield batch;
}

async function timed(label, run) {
  const started = performance.now();
  const result = await run(started);
  if (!result.ok) throw new Error(`${label} failed: ${result.error}`);
  return { result, ms: Math.round(performance.now() - started) };
}

export async function runLargeRepo(config) {
  const client = new NativeVcsClient({
    apiUrl: config.apiUrl, token: config.token, owner: config.owner, repo: config.repo, view: config.view,
    timeoutMs: config.timeoutMs,
  });
  const { profile } = config;
  const seed = [];
  for (const changes of largeRepoBatches(profile)) {
    const pushed = await timed('seed push', (started) => client.push({ changes, message: `Seed ${profile.name}` }, started));
    seed.push({ files: changes.length, ms: pushed.ms });
  }
  const opened = await timed('open', (started) => client.open({ maxManifestEntries: config.maxManifestEntries }, started));
  const files = openPaths(opened.result.json).length;
  if (files < profile.files) throw new Error(`open returned ${files} files; expected at least ${profile.files}`);
  const edit = await timed('single-file push', (started) => client.push({
    changes: [largeRepoFile(profile, 0, Date.now())], message: 'Edit one file',
  }, started));
  const synced = await timed('sync', (started) => client.syncAll({ frontier: frontierOf(opened.result.json) }, started));
  const cloned = await timed('clone', (started) => client.clone(started, { maxManifestEntries: config.maxManifestEntries }));
  return {
    profile,
    seed: { pushes: seed.length, ms: seed.reduce((total, entry) => total + entry.ms, 0) },
    open: { ms: opened.ms, pages: opened.result.pages, files, bytes: opened.result.bytes },
    singleFilePush: { ms: edit.ms },
    sync: { ms: synced.ms },
    clone: { ms: cloned.ms, objects: cloned.result.objects, logicalBytes: cloned.result.logicalBytes },
  };
}

async function main() {
  const config = configuration();
  const report = await runLargeRepo(config);
  await mkdir(config.outputRoot, { recursive: true });
  const path = join(config.outputRoot, `${config.profile.name}-${Date.now()}.json`);
  await writeFile(path, `${JSON.stringify({ generatedAt: new Date().toISOString(), ...report }, null, 2)}\n`);
  console.log(`results: ${path}`);
}
