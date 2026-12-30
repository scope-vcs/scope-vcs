#!/usr/bin/env node
import { randomBytes } from 'node:crypto';
import { copyFile, mkdtemp, readFile, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { performance } from 'node:perf_hooks';
import { setTimeout as sleep } from 'node:timers/promises';
import { pathToFileURL } from 'node:url';

import { fetchRefspec, fetchedTipError, readerRef, requestRef } from './agent-fetch.mjs';
import { agentBranchName, parseMarks, slug, writeAgentHistoryStream, writeSeedStream } from './agent-fixtures.mjs';
import { configuration, exceedsErrorBudget, mergeBatchSize } from './agent-load-config.mjs';
import { nativeFetchAndVerify, nativePushNext, prepareNativeAgents, seedNativeMain } from './agent-native.mjs';
import { latencySummary, persistReport, reportPath, stageRow } from './agent-load-report.mjs';
import { apiJson, authEnvironment, ready, repoPath } from './api-client.mjs';
import { FixtureCleanup } from './fixture-cleanup.mjs';
import { message } from './host.mjs';
import { publicConfig } from './load-config.mjs';
import { execute, trapInterrupts } from './subprocess.mjs';
import { assertSafeTarget } from './target-safety.mjs';

const COMMAND_TIMEOUT_MS = 300_000;
const STAGE_PAUSE_MS = 5000;
const SETUP_PUSH_ATTEMPTS = 5;
const SETUP_PUSH_RETRY_MS = 500;
const activeCommands = new Set();

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) await main();

async function main() {
  const config = configuration();
  assertSafeTarget(config.apiUrl, config.targetKind);
  await ready([config.apiUrl], 30_000, (url) => `${url} is not ready`);
  const context = { config, interrupted: false };
  trapInterrupts(activeCommands, () => { context.interrupted = true; });
  const cleanup = new FixtureCleanup((fixture) => api(config, repoPath(fixture), { method: 'DELETE' }));
  const report = {
    version: 1, generatedAt: new Date().toISOString(), config: publicConfig(config),
    repository: null, seed: null, preparation: null, stages: [], cleanup: null,
  };
  const path = reportPath(config.outputRoot, config.runLabel);
  try {
    const root = cleanup.directory(await mkdtemp(join(tmpdir(), 'scope-agent-load-')), 'fixture');
    const repository = await openRepository(context, cleanup, root, report);
    if (config.protocol === 'native') await runNative(context, repository, report);
    else {
      const agents = await prepareAgents(context, repository, root, report);
      if (config.mode === 'merge') await runMergeStages(context, repository, agents, report);
      else await runPushStages(context, repository, agents, report);
    }
  } finally {
    report.cleanup = await cleanup.run();
    if (report.cleanup.failed.length || context.interrupted) process.exitCode = 1;
    if (exceedsErrorBudget(report.stages, config.maxErrorRate)) {
      console.error(`a stage failed more than ${config.maxErrorRate * 100}% of its operations or completed none`);
      process.exitCode = 1;
    }
    report.completedAt = new Date().toISOString();
    await persistReport(report, path);
    console.log(`results: ${path}`);
  }
}

async function openRepository(context, cleanup, root, report) {
  const { config } = context;
  const base = join(root, 'base');
  let repository;
  if (config.repo) {
    const { owner, name } = config.repo;
    const metadata = await api(config, repoPath({ owner, repo: name }));
    repository = describeRepository(config, owner, name, new URL(metadata.git_remote_url).pathname);
    const started = performance.now();
    await git(['clone', '-q', '--bare', repository.pushUrl, base], { cwd: root, env: authEnvironment(repository.pushUrl, config.token) });
    report.seed = { existing: true, cloneMs: Math.round(performance.now() - started) };
  } else {
    const created = await api(config, '/v1/repos', {
      method: 'POST',
      body: { name: `loadtest-agents-${slug(config.runLabel, 24)}-${randomBytes(3).toString('hex')}`, file_default_zone: 'public' },
    });
    repository = describeRepository(config, created.repo.owner_handle, created.repo.name, new URL(created.init.git_remote_url).pathname);
    cleanup.repository({ owner: repository.owner, repo: repository.name });
    report.seed = await seedMain(context, repository, root);
    await git(['clone', '-q', '--bare', repository.pushUrl, base], { cwd: root, env: authEnvironment(repository.pushUrl, config.token) });
  }
  repository.mainOid = await git(['rev-parse', 'refs/heads/main'], { cwd: base });
  repository.base = base;
  repository.root = root;
  report.repository = { owner: repository.owner, name: repository.name, created: !config.repo, mainOid: repository.mainOid };
  console.log(`repository ${repository.owner}/${repository.name} main ${repository.mainOid.slice(0, 12)}`);
  return repository;
}

function describeRepository(config, owner, name, remotePath) {
  return {
    owner, name,
    view: remotePath.split('/')[2],
    apiPath: repoPath({ owner, repo: name }),
    pushUrl: new URL(remotePath, `${config.apiUrl}/`).toString(),
  };
}

async function seedMain(context, repository, root) {
  const { config } = context;
  const seedDirectory = join(root, 'seed');
  const streamPath = join(root, 'seed.fast-import');
  const started = performance.now();
  await git(['init', '-q', '--bare', seedDirectory]);
  await writeSeedStream(streamPath, config.seedFiles, config.seedFileBytes);
  await git(['fast-import', '--quiet'], { env: { GIT_DIR: seedDirectory }, stdinPath: streamPath });
  const head = await git(['rev-parse', 'refs/heads/main'], { cwd: seedDirectory });
  const generatedMs = Math.round(performance.now() - started);
  const pushStarted = performance.now();
  await git(['push', '-q', repository.pushUrl, `${head}:refs/heads/main`], {
    cwd: seedDirectory,
    env: authEnvironment(repository.pushUrl, config.token),
  });
  const pushMs = Math.round(performance.now() - pushStarted);
  console.log(`seeded main ${head.slice(0, 12)} with ${config.seedFiles} file(s): generated in ${generatedMs} ms, pushed in ${pushMs} ms`);
  return { existing: false, files: config.seedFiles, fileBytes: config.seedFileBytes, generatedMs, pushMs };
}

async function runNative(context, repository, report) {
  const { config } = context;
  const started = performance.now();
  report.nativeSeed = await seedNativeMain(config, repository, { existing: Boolean(config.repo) });
  const agents = prepareNativeAgents(config, repository);
  report.preparation = { protocol: 'native', agents: agents.length, commitsPerAgent: config.commits, deltaBytes: config.deltaBytes, ms: Math.round(performance.now() - started) };
  console.log(`seeded native main and prepared ${agents.length} native agents in ${report.preparation.ms} ms`);
  await runPushStages(context, repository, agents, report);
}

async function prepareAgents(context, repository, root, report) {
  const { config } = context;
  const started = performance.now();
  const agents = await mapConcurrent(
    Array.from({ length: config.agents }, (_, index) => index),
    config.prepConcurrency,
    (index) => prepareAgent(context, repository, root, index),
  );
  report.preparation = {
    agents: agents.length, commitsPerAgent: config.commits, deltaBytes: config.deltaBytes,
    ms: Math.round(performance.now() - started),
  };
  console.log(`prepared ${agents.length} agents x ${config.commits} commits in ${report.preparation.ms} ms`);
  const pushStarted = performance.now();
  await mapConcurrent(agents, config.prepConcurrency, (agent) => pushFirstHead(repository, agent, config.token));
  report.preparation.openRequests = agents.length;
  report.preparation.pushMs = Math.round(performance.now() - pushStarted);
  console.log(`opened ${agents.length} requests with a first push in ${report.preparation.pushMs} ms`);
  return agents;
}

async function pushFirstHead(repository, agent, token) {
  for (let attempt = 1; ; attempt += 1) {
    const result = await pushNext(repository, agent, token);
    if (result.ok) return;
    if (attempt === SETUP_PUSH_ATTEMPTS) throw new Error(`first push of ${agent.name} failed ${attempt} times: ${result.error}`);
    await sleep(SETUP_PUSH_RETRY_MS * 2 ** (attempt - 1));
  }
}

async function borrowBase(repository, directory) {
  await writeFile(join(directory, 'objects', 'info', 'alternates'), `${join(repository.base, 'objects')}\n`);
  try { await copyFile(join(repository.base, 'shallow'), join(directory, 'shallow')); }
  catch (error) { if (error.code !== 'ENOENT') throw error; }
}

async function prepareAgent(context, repository, root, index) {
  const { config } = context;
  const name = agentBranchName(config.runLabel, index);
  const request = await api(config, `${repository.apiPath}/requests`, {
    method: 'POST', body: { name, title: `Load agent ${index}`, view: repository.view },
  });
  const directory = join(root, `agent-${index}`);
  const streamPath = join(root, `agent-${index}.fast-import`);
  const marksPath = join(root, `agent-${index}.marks`);
  await git(['init', '-q', '--bare', directory]);
  await borrowBase(repository, directory);
  await writeAgentHistoryStream(streamPath, { name, baseOid: repository.mainOid, commits: config.commits, deltaBytes: config.deltaBytes });
  await git(['fast-import', '--quiet', `--export-marks=${marksPath}`], {
    env: { GIT_DIR: directory }, stdinPath: streamPath,
  });
  const commits = parseMarks(await readFile(marksPath, 'utf8'), config.commits);
  const trees = await git(['rev-parse', ...commits.map((oid) => `${oid}^{tree}`)], { env: { GIT_DIR: directory } });
  return {
    index, name, directory, ref: requestRef(name),
    requestId: request.request.id,
    commits, trees: trees.split('\n'),
    next: 0,
    firstAttempts: new Map(), readers: new Map(),
  };
}

async function pushNext(repository, agent, token) {
  const oid = agent.commits[agent.next];
  const environment = { GIT_DIR: agent.directory, ...authEnvironment(repository.pushUrl, token) };
  const started = performance.now();
  if (!agent.firstAttempts.has(oid)) agent.firstAttempts.set(oid, started);
  const result = await attempt(
    ['-c', 'push.recurseSubmodules=no', 'push', '-q', repository.pushUrl, `+${oid}:${agent.ref}`],
    { env: environment },
  );
  const durationMs = performance.now() - started;
  if (result.ok) {
    agent.next += 1;
    return { ok: true, durationMs, oid, position: agent.next - 1, firstAttemptMs: agent.firstAttempts.get(oid) };
  }
  return { ok: false, durationMs, error: result.error };
}

async function readerRepository(repository, agent, readerIndex) {
  if (!agent.readers.has(readerIndex)) {
    agent.readers.set(readerIndex, (async () => {
      const directory = join(repository.root, `reader-${agent.index}-${readerIndex}`);
      await git(['init', '-q', '--bare', directory]);
      await borrowBase(repository, directory);
      return directory;
    })());
  }
  return agent.readers.get(readerIndex);
}

async function fetchAndVerify(context, repository, agent, push, readerIndex) {
  const { config } = context;
  let sample;
  try {
    const directory = await readerRepository(repository, agent, readerIndex);
    const localRef = readerRef(agent.index, readerIndex, push.position);
    const started = performance.now();
    const fetched = await attempt(
      ['-c', 'protocol.version=2', 'fetch', '-q', '--no-tags', repository.pushUrl, fetchRefspec(agent.name, localRef)],
      { env: { GIT_DIR: directory, ...authEnvironment(repository.pushUrl, config.token) } },
    );
    const fetchMs = performance.now() - started;
    const reader = (args) => attempt(args, { env: { GIT_DIR: directory } });
    const error = fetched.ok ? await fetchedTipError(reader, localRef, agent.trees, push.position) : fetched.error;
    const verifiedMs = performance.now();
    sample = {
      fetch: { ok: !error, durationMs: fetchMs, ...(error && { error }) },
      pushToFetch: { ok: !error, durationMs: verifiedMs - push.firstAttemptMs, ...(error && { error }) },
    };
  } catch (error) {
    const failure = message(error).slice(0, 300);
    sample = { fetch: { ok: false, durationMs: 0, error: failure }, pushToFetch: { ok: false, durationMs: 0, error: failure } };
  }
  return sample;
}

async function runPushStages(context, repository, agents, report) {
  const { config } = context;
  const native = config.protocol === 'native';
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
        const result = await (native ? nativePushNext(config, repository, agent) : pushNext(repository, agent, config.token));
        samples.push(result);
        if (result.ok) {
          for (let reader = 0; reader < config.fetchesPerPush; reader += 1) {
            readerRuns.push(native ? nativeFetchAndVerify(config, repository, result) : fetchAndVerify(context, repository, agent, result, reader));
          }
        }
      }
    }));
    const wallSeconds = (performance.now() - started) / 1000;
    const readerSamples = await Promise.all(readerRuns);
    record(report, {
      ...stageRow({ mode: 'push', concurrency, samples, wallSeconds, startedAt, completedAt: new Date().toISOString() }),
      ...(native && { protocol: 'native' }),
      fetchesPerPush: config.fetchesPerPush,
      ...(native && { conflictRetries: samples.reduce((total, sample) => total + (sample.conflictRetries || 0), 0) }),
      ...(config.fetchesPerPush > 0 && {
        pushToFetch: latencySummary(readerSamples.map((entry) => entry.pushToFetch)),
        fetch: latencySummary(readerSamples.map((entry) => entry.fetch)),
        ...(native && { fetchBytes: readerSamples.reduce((total, entry) => total + (entry.fetch.bytes || 0), 0) }),
      }),
      exhaustedAgents: active.filter((agent) => agent.next >= agent.commits.length).length,
    });
    if (position < config.stages.length - 1) await sleep(STAGE_PAUSE_MS);
  }
}

export async function submitForMerge(agents, concurrency, preparation, submit) {
  const started = performance.now();
  try {
    const ready = await mapConcurrent(agents, concurrency, async ({ index, requestId }) => {
      const { request } = await submit(requestId);
      return { index, requestId, headOid: request.change.head_oid };
    });
    preparation.submitted = ready.length;
    return ready;
  } catch (error) {
    preparation.submitError = message(error).slice(0, 300);
    throw error;
  } finally {
    preparation.submitMs = Math.round(performance.now() - started);
  }
}

async function runMergeStages(context, repository, agents, report) {
  const { config } = context;
  const ready = await submitForMerge(agents, config.prepConcurrency, report.preparation, (requestId) =>
    api(config, `${repository.apiPath}/requests/${requestId}/submit`, { method: 'POST', body: {} }));
  console.log(`submitted ${ready.length} requests in ${report.preparation.submitMs} ms`);
  let cursor = 0;
  for (const concurrency of config.stages) {
    if (context.interrupted) break;
    const batch = ready.slice(cursor, cursor + mergeBatchSize(config.mergesPerStage, concurrency));
    cursor += batch.length;
    const samples = [];
    const startedAt = new Date().toISOString();
    const started = performance.now();
    await mapConcurrent(batch, concurrency, async (agent) => {
      const operationStarted = performance.now();
      try {
        await api(config, `${repository.apiPath}/requests/${agent.requestId}/merge`, {
          method: 'POST', body: { expected_head_oid: agent.headOid },
        });
        samples.push({ ok: true, durationMs: performance.now() - operationStarted });
      } catch (error) {
        samples.push({ ok: false, durationMs: performance.now() - operationStarted, error: message(error).slice(0, 300) });
      }
    });
    record(report, stageRow({ mode: 'merge', concurrency, samples, wallSeconds: (performance.now() - started) / 1000, startedAt, completedAt: new Date().toISOString() }));
  }
}

function record(report, row) {
  report.stages.push(row);
  console.log(JSON.stringify(row));
}

async function mapConcurrent(items, concurrency, operation) {
  const queue = [...items];
  const results = [];
  let failure = null;
  await Promise.allSettled(Array.from({ length: Math.min(concurrency, queue.length) }, async () => {
    while (queue.length && !failure) {
      const item = queue.shift();
      try { results.push(await operation(item)); }
      catch (error) { failure ??= error; }
    }
  }));
  if (failure) throw failure;
  return results.sort((left, right) => (left?.index ?? 0) - (right?.index ?? 0));
}

async function attempt(args, options = {}) {
  const execution = await execute('git', args, {
    cwd: options.cwd, env: options.env, stdinPath: options.stdinPath,
    captureStdout: true, timeoutMs: COMMAND_TIMEOUT_MS, activeCommands,
  });
  return { ok: execution.ok, stdout: execution.stdout.trim(), error: execution.ok ? null : failureText(execution) };
}

async function git(args, options) {
  const result = await attempt(args, options);
  if (!result.ok) throw new Error(`git ${args.slice(0, 3).join(' ')}: ${result.error}`);
  return result.stdout;
}

function failureText(execution) {
  const lines = execution.stderr.split('\n').filter((line) => /error|fatal|remote:|!/.test(line));
  const prefix = execution.timedOut ? 'client timeout (SIGKILL): ' : '';
  return `${prefix}${lines.slice(-2).join(' | ') || execution.error || String(execution.signal ?? execution.code)}`.slice(0, 300);
}

function api(config, path, options = {}) {
  return apiJson(config.apiUrl, config.token, path, { ...options, timeoutMs: COMMAND_TIMEOUT_MS, detailBytes: 300 });
}
