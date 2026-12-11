import { reportIssue } from './report-issue.mjs';

const BUDGET_SECONDS = 450;
const SAMPLE_SIZE = 10;
const MAX_RUNS = 200;
export const ISSUE_TITLE = 'Pull request CI is over its time budget';
const PAGE_SIZE = 50;

const successfulJobs = run => run.jobs.filter(job => job.conclusion === 'success');

export function slowJobs(runs) {
  const samples = new Map();
  for (const run of runs) {
    const started = Date.parse(run.startedAt);
    for (const job of successfulJobs(run)) {
      const runs = samples.get(job.name) ?? [];
      if (runs.length < SAMPLE_SIZE) runs.push({ seconds: (Date.parse(job.completedAt) - started) / 1000, url: run.url });
      samples.set(job.name, runs);
    }
  }
  return [...samples]
    .filter(([, runs]) => runs.length === SAMPLE_SIZE)
    .map(([name, runs]) => ({ name, medianSeconds: median(runs.map(run => run.seconds)), runs }))
    .filter(job => job.medianSeconds > BUDGET_SECONDS)
    .sort((left, right) => right.medianSeconds - left.medianSeconds);
}

function median(values) {
  if (!values.length) return undefined;
  const sorted = [...values].sort((left, right) => left - right);
  const middle = Math.floor(sorted.length / 2);
  return sorted.length % 2 ? sorted[middle] : (sorted[middle - 1] + sorted[middle]) / 2;
}

function durationIssueBody(jobs, runUrl) {
  const minutes = seconds => (seconds / 60).toFixed(1);
  return [
    `Over its last ${SAMPLE_SIZE} successful pull request runs, each job below took longer than ${minutes(BUDGET_SECONDS)} minutes, measured from run start to job end. The median is shown.`,
    '',
    '| Job | Median minutes | Slowest sampled run |',
    '| --- | --- | --- |',
    ...jobs.map(job => {
      const slowest = job.runs.reduce((left, right) => (right.seconds > left.seconds ? right : left));
      return `| \`${job.name.replace(/[`\r\n|]/g, '')}\` | ${minutes(job.medianSeconds)} | [${minutes(slowest.seconds)} min](${slowest.url}) |`;
    }),
    '',
    `[Duration check](${runUrl})`,
  ].join('\n');
}

export async function recentPullRequestRuns({ github, owner, repo, since }) {
  const sameRepository = run => run.head_repository?.full_name === `${owner}/${repo}`;
  const samples = new Map();
  const seen = new Set();
  const runs = [];
  for (let page = 1; runs.length < MAX_RUNS; page += 1) {
    const { data } = await github.rest.actions.listWorkflowRuns({
      owner, repo, workflow_id: 'ci.yml', event: 'pull_request', status: 'success', per_page: PAGE_SIZE, page,
    });
    const current = data.workflow_runs.filter(run => Date.parse(run.run_started_at) >= Date.parse(since));
    for (const run of current.filter(run => run.run_attempt === 1 && sameRepository(run))) {
      if (runs.length === MAX_RUNS) break;
      const jobs = await github.paginate(github.rest.actions.listJobsForWorkflowRun, {
        owner, repo, run_id: run.id, per_page: 100,
      });
      const recorded = {
        url: run.html_url,
        startedAt: run.created_at,
        jobs: jobs.map(job => ({ name: job.name, conclusion: job.conclusion, completedAt: job.completed_at })),
      };
      for (const job of recorded.jobs) seen.add(job.name);
      for (const job of successfulJobs(recorded)) samples.set(job.name, (samples.get(job.name) ?? 0) + 1);
      runs.push(recorded);
    }
    const enough = runs.length >= SAMPLE_SIZE && [...seen].every(name => (samples.get(name) ?? 0) >= SAMPLE_SIZE);
    if (current.length < PAGE_SIZE || enough) break;
  }
  return runs;
}

async function latestWorkflowChange({ github, owner, repo }) {
  const { data } = await github.rest.repos.listCommits({ owner, repo, sha: 'main', path: '.github/workflows', per_page: 1 });
  return data[0].commit.committer.date;
}

async function releaseSample({ github, owner, repo }) {
  const { data } = await github.rest.actions.listWorkflowRuns({
    owner, repo, workflow_id: 'release.yml', branch: 'main', status: 'completed', per_page: PAGE_SIZE,
  });
  const releases = [];
  for (const run of data.workflow_runs) {
    if (!['success', 'failure'].includes(run.conclusion)) continue;
    if (run.conclusion === 'success') {
      const jobs = await github.paginate(github.rest.actions.listJobsForWorkflowRun, {
        owner, repo, run_id: run.id, per_page: 100,
      });
      if (!jobs.some(job => job.name === 'Deploy production' && job.conclusion === 'success')) continue;
    }
    releases.push(run);
    if (releases.length === 20) break;
  }
  return releases;
}

function timingSummary(runs, releases) {
  const times = runs.flatMap(run => successfulJobs(run)
    .filter(job => job.name === 'Required PR checks')
    .map(job => (Date.parse(job.completedAt) - Date.parse(run.startedAt)) / 1000))
    .sort((a, b) => a - b);
  const shipped = releases.filter(run => run.conclusion === 'success');
  const firstPass = shipped.filter(run => run.run_attempt === 1).length;
  const releaseTimes = shipped.map(run => (Date.parse(run.updated_at) - Date.parse(run.created_at)) / 1000);
  const minutes = seconds => Number.isFinite(seconds) ? (seconds / 60).toFixed(1) + ' min' : 'Pending';
  return [
    '| Measure | Observed | Target |',
    '| --- | --- | --- |',
    `| Median CI | ${minutes(median(times))} | < 4 min |`,
    `| 90th percentile CI | ${minutes(times[Math.ceil(times.length * 0.9) - 1])} | < 6 min |`,
    `| Median release | ${minutes(median(releaseTimes))} | < 15 min |`,
    `| Released on first attempt | ${releases.length ? (100 * firstPass / releases.length).toFixed(1) + '%' : 'Pending'} | ≥ 95% |`,
    '',
    `CI includes ${times.length} first-attempt successes since the last workflow change. ` +
    `Of ${releases.length} recent releases excluding cancellations and no-ops, ${shipped.length} shipped. Release duration includes reruns.`,
  ].join('\n');
}

export async function reportCiDuration({ github, owner, repo, runUrl, summary }) {
  const since = await latestWorkflowChange({ github, owner, repo });
  const runs = await recentPullRequestRuns({ github, owner, repo, since });
  const jobs = slowJobs(runs);
  const releases = await releaseSample({ github, owner, repo });
  await summary.addRaw(timingSummary(runs, releases)).write();
  if (!jobs.length) return null;
  return reportIssue({ github, owner, repo, title: ISSUE_TITLE, body: durationIssueBody(jobs, runUrl) });
}
