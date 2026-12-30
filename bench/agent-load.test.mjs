import assert from 'node:assert/strict';
import test from 'node:test';

import { exceedsErrorBudget } from './agent-load-config.mjs';
import { latencySummary, stageRow } from './agent-load-report.mjs';
import { submitForMerge } from './agent-load.mjs';

test('a failed submission cannot turn a planned merge batch into a smaller passing run', async () => {
  const agents = [0, 1, 2, 3].map((index) => ({ index, requestId: `req_${index}` }));
  const submit = (id) => ({ request: { change: { head_oid: `head_${id}` } } });
  const preparation = {};
  const seen = [];
  const tick = () => new Promise((resolve) => setImmediate(resolve));
  await assert.rejects(submitForMerge(agents, 2, preparation, async (id) => {
    seen.push(id);
    if (id === 'req_1') throw new Error('submit failed');
    await tick();
    return submit(id);
  }), /submit failed/);
  assert.deepEqual(seen, ['req_0', 'req_1']);
  assert.equal(preparation.submitError, 'submit failed');
  const retry = await submitForMerge(agents, 2, {}, async (id) => {
    if (id === 'req_0') await tick();
    return submit(id);
  });
  assert.deepEqual(retry.map(({ headOid }) => headOid), ['head_req_0', 'head_req_1', 'head_req_2', 'head_req_3']);
});

test('one rare failure counts against the budget for both writes and follow-up fetches', () => {
  const success = { ok: true, durationMs: 1 };
  const samples = [...Array(200).fill(success), { ok: false, error: 'HTTP 503' }];
  const stage = stageRow({ mode: 'push', samples, wallSeconds: 1 });
  const withFetch = { ...latencySummary([success]), fetch: latencySummary(samples) };
  for (const row of [stage, withFetch]) {
    assert.equal(exceedsErrorBudget([row], 0), true);
    assert.equal(exceedsErrorBudget([row], 1 / 201), false);
  }
});
