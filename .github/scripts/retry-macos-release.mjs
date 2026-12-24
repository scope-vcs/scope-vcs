const unassigned = 'The job was not acquired by Runner of type hosted even after multiple attempts';

const MAX_ATTEMPTS = 8;

export async function retryMacRelease(github, repository, run) {
  if (run.run_attempt >= MAX_ATTEMPTS) return 'Automatic retry limit reached.';
  const { actions, checks, repos } = github.rest;
  const attempt = { ...repository, run_id: run.id, attempt_number: run.run_attempt };
  const jobs = await github.paginate(actions.listJobsForWorkflowRunAttempt, { ...attempt, per_page: 100 });
  const blocked = jobs.filter(job => !['success', 'skipped'].includes(job.conclusion));
  if (!blocked.length) return 'No blocked jobs.';

  for (const job of blocked) {
    if (job.conclusion !== 'cancelled' || job.runner_id !== 0 || job.steps?.length !== 0 ||
        !/^(CLI validation|Apple Silicon CLI) \/ macOS /.test(job.name) || !job.labels.some(label => label.startsWith('macos-'))) {
      return `Not a Mac capacity failure: ${job.name}.`;
    }
    const annotations = await github.paginate(checks.listAnnotations, {
      ...repository, check_run_id: Number(job.check_run_url.split('/').at(-1)),
    });
    if (!annotations.some(item => item.annotation_level === 'failure' && item.message === unassigned)) {
      return `No runner assignment failure for ${job.name}.`;
    }
  }

  const { data: main } = await repos.getBranch({ ...repository, branch: 'main' });
  const { data } = await actions.listWorkflowRuns({
    ...repository, workflow_id: 'release.yml', branch: 'main',
  });
  const queuedFallback = other => other.id !== run.id && other.event === 'schedule' &&
    other.head_sha === run.head_sha && other.created_at < run.updated_at;
  const latest = data.workflow_runs.find(other => !queuedFallback(other));
  if (main.commit.sha !== run.head_sha || latest?.id !== run.id ||
      latest.run_attempt !== run.run_attempt || latest.conclusion !== 'failure') {
    return 'The release was superseded or already retried.';
  }
  await actions.reRunWorkflowFailedJobs({ ...repository, run_id: run.id });
  return `Retried ${blocked.map(job => job.name).join(', ')} and dependent jobs.`;
}
