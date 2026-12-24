import assert from 'node:assert/strict';
import test from 'node:test';
import { retryMacRelease } from './retry-macos-release.mjs';

const job = {
  name: 'CLI validation / macOS Intel / native checks', labels: ['macos-15-intel'],
  conclusion: 'cancelled', steps: [], runner_id: 0, check_run_url: 'https://api.github.com/repos/test/repo/check-runs/19',
};
const capacity = {
  annotation_level: 'failure',
  message: 'The job was not acquired by Runner of type hosted even after multiple attempts',
};
const run = { id: 42, run_attempt: 1, head_sha: 'abc', conclusion: 'failure', updated_at: '2026-12-14T16:17:00Z' };

async function retries({ jobs = [job], annotations = [capacity], latest = run, main = run.head_sha, attempt = run } = {}) {
  const calls = [];
  const github = {
    rest: {
      actions: {
        listJobsForWorkflowRunAttempt: () => jobs,
        listWorkflowRuns: () => ({ data: { workflow_runs: [latest, attempt] } }),
        reRunWorkflowFailedJobs: request => calls.push(request),
      },
      checks: { listAnnotations: ({ check_run_id }) => check_run_id === 19 ? annotations : [] },
      repos: { getBranch: () => ({ data: { commit: { sha: main } } }) },
    },
    paginate: (method, params) => method(params),
  };
  await retryMacRelease(github, { owner: 'test', repo: 'repo' }, attempt);
  return calls;
}

test('retries the failed release jobs only when GitHub never assigned the Mac', async () => {
  const appleSilicon = { ...job, name: 'Apple Silicon CLI / macOS Apple Silicon / native checks', labels: ['macos-26'] };
  const jobs = [job, appleSilicon, { conclusion: 'success' }, { conclusion: 'skipped' }];
  assert.deepEqual(await retries({ jobs }), [{ owner: 'test', repo: 'repo', run_id: 42 }]);
  assert.deepEqual(await retries({ annotations: [{ annotation_level: 'failure', message: 'Cancelled by user' }] }), []);
  assert.deepEqual(await retries({ jobs: [{ ...job, runner_id: 123, steps: [{ name: 'Checkout' }] }] }), []);
  assert.deepEqual(await retries({ jobs: [...jobs, { conclusion: 'failure', name: 'Tests' }] }), []);
});

test('leaves an older revision, superseded release or manual retry alone', async () => {
  assert.deepEqual(await retries({ main: 'def' }), []);
  assert.deepEqual(await retries({ latest: { ...run, id: 43 } }), []);
  assert.deepEqual(await retries({ latest: { ...run, run_attempt: 2 } }), []);
  const waiting = { ...run, run_attempt: 7 };
  assert.equal((await retries({ latest: waiting, attempt: waiting })).length, 1);
  const exhausted = { ...run, run_attempt: 8 };
  assert.deepEqual(await retries({ latest: exhausted, attempt: exhausted }), []);
});

test('a fallback scheduled while the release waited for a Mac does not suppress recovery', async () => {
  const latest = { ...run, id: 43, event: 'schedule', created_at: '2026-12-14T16:11:00Z' };
  assert.equal((await retries({ latest })).length, 1);
});
