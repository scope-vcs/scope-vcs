import { resolve } from 'node:path';

import { boundedNumber, enumValue, nonEmpty, nonNegativeInteger, positiveInteger, positiveNumber, required } from './env.mjs';
import { parseStages } from './load-config.mjs';
import { validateTargetKind } from './target-safety.mjs';

const MODES = new Set(['push', 'merge']);
const PROTOCOLS = new Set(['git', 'native']);
const SINGLE_SEED_FILE_BYTES = 64 * 1024;
const TREE_SEED_FILE_BYTES = 64;

export function mergeBatchSize(mergesPerStage, concurrency) {
  return Math.max(mergesPerStage, concurrency);
}

export function exceedsErrorBudget(stages, maxErrorRate) {
  if (maxErrorRate >= 1) return false;
  return stages.length === 0 || stages
    .flatMap((stage) => [stage, stage.fetch].filter(Boolean))
    .some(({ ok, errorRate }) => ok === 0 || errorRate > maxErrorRate);
}

export function seedFileBytes(seedFiles) {
  return seedFiles === 1 ? SINGLE_SEED_FILE_BYTES : TREE_SEED_FILE_BYTES;
}

export function configuration(env = process.env) {
  const targetKind = nonEmpty('SCOPE_BENCH_TARGET_KIND', 'loadtest', env);
  validateTargetKind(targetKind);
  const mode = enumValue('SCOPE_AGENT_MODE', 'push', MODES, env);
  const protocol = enumValue('SCOPE_AGENT_PROTOCOL', env.SCOPE_LOAD_PROTOCOL_LABEL?.trim() === 'native' ? 'native' : 'git', PROTOCOLS, env);
  if (protocol === 'native' && mode === 'merge') {
    throw new Error('SCOPE_AGENT_MODE=merge is not supported with SCOPE_AGENT_PROTOCOL=native; use SCOPE_AGENT_PROTOCOL=git');
  }
  const stages = stageList(env.SCOPE_AGENT_STAGES || '1,8,32,128');
  const agents = positiveInteger('SCOPE_AGENT_COUNT', Math.max(...stages), env);
  if (mode === 'push' && agents < Math.max(...stages)) {
    throw new Error('SCOPE_AGENT_COUNT must be at least the largest SCOPE_AGENT_STAGES value in push mode');
  }
  const mergesPerStage = positiveInteger('SCOPE_AGENT_MERGES_PER_STAGE', 40, env);
  const mergeRequests = stages.reduce((total, stage) => total + mergeBatchSize(mergesPerStage, stage), 0);
  if (mode === 'merge' && agents < mergeRequests) {
    throw new Error(`SCOPE_AGENT_COUNT must be at least ${mergeRequests} to give every merge stage a full batch`);
  }
  const seedFiles = positiveInteger('SCOPE_AGENT_SEED_FILES', 1, env);
  return {
    apiUrl: required('SCOPE_BENCH_API_URL', env).replace(/\/$/, ''),
    token: required('SCOPE_BENCH_AUTH_TOKEN', env),
    targetKind,
    mode,
    protocol,
    stages,
    stageSeconds: positiveNumber('SCOPE_AGENT_STAGE_SECONDS', 30, env),
    agents,
    commits: positiveInteger('SCOPE_AGENT_COMMITS', 40, env),
    fetchesPerPush: nonNegativeInteger('SCOPE_AGENT_FETCHES_PER_PUSH', 1, env),
    deltaBytes: positiveInteger('SCOPE_AGENT_DELTA_BYTES', 4096, env),
    mergesPerStage,
    prepConcurrency: positiveInteger('SCOPE_AGENT_PREP_CONCURRENCY', 16, env),
    repo: existingRepository(env.SCOPE_AGENT_REPO),
    seedFiles,
    seedFileBytes: seedFileBytes(seedFiles),
    maxErrorRate: boundedNumber('SCOPE_AGENT_MAX_ERROR_RATE', 1, 0, 1, env),
    runLabel: nonEmpty('SCOPE_BENCH_RUN_LABEL', 'unlabeled', env),
    outputRoot: resolve(env.SCOPE_BENCH_OUTPUT_DIR || '.tmp/bench/agent-load'),
  };
}

function stageList(value) {
  try { return parseStages(value); }
  catch (error) { throw new Error(`SCOPE_AGENT_STAGES ${error.message}`); }
}

function existingRepository(value) {
  const text = value?.trim();
  if (!text) return null;
  const match = /^([^/\s]+)\/([^/\s]+)$/.exec(text);
  if (!match) throw new Error('SCOPE_AGENT_REPO must be owner/name');
  return { owner: match[1], name: match[2] };
}
