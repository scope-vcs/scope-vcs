import assert from 'node:assert/strict';
import test from 'node:test';

import { evaluateStage, stageResult } from './railway-load.mjs';
import { logText, nativeLockFields, nativeStages, summarizeNativeLocks } from './railway-telemetry.mjs';
import { assertRailwayPreview, assertSafeTarget, validateTargetKind } from './target-safety.mjs';

test('load target guard accepts only local or loadtest hosts', () => {
  assert.doesNotThrow(() => assertSafeTarget('http://localhost:8080'));
  assert.doesNotThrow(() => assertSafeTarget('https://scope-api-loadtest.up.railway.app'));
  assert.throws(() => assertSafeTarget('https://scope-api-production.up.railway.app'), /refusing non-loadtest target/);
  assert.throws(() => assertSafeTarget('https://notloadtest.example.com'), /refusing non-loadtest target/);
});

test('load target guard requires an explicit staging opt-in', () => {
  assert.throws(() => assertSafeTarget('https://scope-api-staging.up.railway.app'), /refusing non-loadtest target/);
  assert.doesNotThrow(() => assertSafeTarget('https://scope-api-staging.up.railway.app', 'staging'));
  assert.throws(
    () => assertSafeTarget('https://scope-api-production.up.railway.app', 'staging'),
    /refusing non-staging target/,
  );
  assert.throws(() => validateTargetKind('production'), /must be loadtest, staging, or preview/);
});

test('load target guard accepts preview hosts only with an explicit opt-in', () => {
  const preview = 'https://scope-api-pr-880.up.railway.app';
  assert.throws(() => assertSafeTarget(preview), /refusing non-loadtest target/);
  assert.doesNotThrow(() => assertSafeTarget(preview, 'preview'));
  assert.doesNotThrow(() => assertRailwayPreview(preview, 'preview'));
  assert.throws(() => assertRailwayPreview('http://localhost:8080', 'preview'), /Railway preview/);
  assert.throws(() => assertRailwayPreview('https://api-pr-23.example.com', 'preview'), /Railway preview/);
  assert.throws(() => assertRailwayPreview(preview, 'staging'), /Railway preview/);
  assert.doesNotThrow(() => assertSafeTarget('https://scope-git-pr-12.up.railway.app', 'preview'));
  assert.doesNotThrow(() => assertSafeTarget('http://localhost:8080', 'preview'));
  for (const host of [
    'https://scope-api-production.up.railway.app',
    'https://scope-api-pr-abc.up.railway.app',
    'https://scope-api-loadtest.up.railway.app',
    'https://scope-api-xpr-880.up.railway.app',
    'https://scope-api-production-pr-880.up.railway.app',
    'https://api.example.com/pr-880',
  ]) {
    assert.throws(() => assertSafeTarget(host, 'preview'), /refusing non-preview target/, host);
  }
});

test('overlap conflicts do not inflate committed throughput or hide other failures', () => {
  const committed = { ok: true, stage: 'apply', durationMs: 15, prepareMs: 5, applyMs: 10 };
  const stale = { ok: false, stage: 'apply', status: 409, durationMs: 25, expectedConflict: true };
  const expired = { ...stale, expectedConflict: false, error: 'HTTP 409 ticket expired' };
  const stage = stageResult('native-overlap', 2, [committed, stale], 1);
  assert.equal(evaluateStage(stage, 25).healthy, true);
  assert.equal(stage.throughputPerSecond, 1);
  assert.equal(stage.latency.committedMs.p95, 15);
  assert.equal(stage.latency.conflictMs.p95, 25);
  const failed = stageResult('native-overlap', 2, [committed, stale, expired], 1);
  assert.equal(evaluateStage(failed, 25).healthy, false);
  assert.deepEqual(failed.failures, [expired]);
  assert.equal(evaluateStage(stageResult('native-overlap', 2, [stale], 1), 25).healthy, false);
});

test('Railway lock timings separate failed waits and maintenance from committed pushes', () => {
  const fields = { repo_id: 'user/loadtest-hot', operation: 'commit', outcome: 'committed' };
  const event = (attributes) => nativeLockFields(logText({
    message: 'native VCS repository lock timing', attributes: { ...fields, ...attributes },
  }));
  const summary = summarizeNativeLocks([
    event({ wait_us: 0, hold_us: 21, query_us: 18 }),
    event({ outcome: 'Deadlock', wait_us: 900 }),
    event({ operation: 'compact_inline', wait_us: 25, hold_us: 600 }),
  ]);
  const commit = summary.find((row) => row.operation === 'commit' && row.outcome === 'committed');
  assert.equal(commit.waitUs.p95, 0);
  assert.equal(commit.queryUs.p95, 18);
  assert.equal(commit.holdUs.p95, 21);
  assert.equal(summary.find((row) => row.outcome === 'Deadlock').holdUs, null);
  const stage = stageResult('native-maintenance', 2, [{ ok: true, stage: 'apply', durationMs: 12 }], 1,
    '2026-12-11T00:00:01Z', '2026-12-11T00:00:02Z');
  const [measured] = nativeStages([{ name: stage.name, repository: fields.repo_id, stages: [stage] }], [
    { ...event({ wait_us: 8 }), timestamp: '2026-12-11T00:00:01.100Z' },
    { ...event({ operation: 'compact_inline' }), timestamp: '2026-12-11T00:00:00.950Z' },
    { ...event({ operation: 'compact_inline', repo_id: 'another/repo' }), timestamp: '2026-12-11T00:00:01.200Z' },
  ]);
  assert.equal(measured.observedCommits, 1);
  assert.equal(measured.compactions, 0);
  assert.equal(measured.valid, false);
  const workloads = [{ name: stage.name, repository: fields.repo_id, stages: [stage] }];
  assert.equal(nativeStages(workloads, [])[0].valid, false);
  const events = [
    { ...event({ wait_us: 8 }), timestamp: stage.startedAt },
    { ...event({ operation: 'compact_inline' }), timestamp: stage.startedAt },
  ];
  assert.equal(nativeStages(workloads, events)[0].valid, true);
  assert.equal(nativeStages(workloads, events, true)[0].valid, false);
});
