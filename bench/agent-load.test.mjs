import assert from 'node:assert/strict';
import test from 'node:test';

import { exceedsErrorBudget } from './agent-load-config.mjs';
import { latencySummary, stageRow } from './agent-load-report.mjs';
import { runMergeStages } from './agent-load.mjs';

test('a failed submission cannot turn a planned merge batch into a smaller passing run', async (t) => {
  const config = { apiUrl: 'https://scope.test', prepConcurrency: 1, stages: [1], mergesPerStage: 2 };
  const agents = [{ requestId: 'ready' }, { requestId: 'refused' }];
  const report = { preparation: {}, stages: [] };
  t.mock.method(globalThis, 'fetch', async (url) => {
    if (url.endsWith('/refused/submit')) return new Response('unavailable', { status: 503 });
    return Response.json({ request: { change: { head_oid: 'ready' } } });
  });
  await assert.rejects(runMergeStages({ config }, { apiPath: '/repo' }, agents, report), /HTTP 503/);
  assert.equal(report.preparation.submitted, 1);
  assert.match(report.preparation.submitError, /refused\/submit/);
  assert.deepEqual(report.stages, []);
});

test('a single failure counts against the budget for both writes and follow-up fetches', () => {
  const success = { ok: true, durationMs: 1 };
  const samples = [...Array(200).fill(success), { ok: false, error: 'HTTP 503' }];
  const stage = stageRow({ mode: 'push', samples, wallSeconds: 1 });
  const withFetch = { ...latencySummary([success]), fetch: latencySummary(samples) };
  for (const row of [stage, withFetch]) {
    assert.equal(exceedsErrorBudget([row], 0), true);
    assert.equal(exceedsErrorBudget([row], 1 / 201), false);
  }
});
