import type { GitHubConnectionResponse } from '../../api/types.generated'

type GitHubImportStatus = { text: string; tone: 'muted' | 'danger' }

function importStatus(
  job: { state: 'queued' | 'running' | 'succeeded' | 'failed'; error: string | null } | null,
  noun: { plural: string; singular: string; title: string },
): GitHubImportStatus | null {
  if (!job) return null
  if (job.state === 'queued' || job.state === 'running') {
    return { text: job.error ? `Retrying ${noun.singular} import` : `Importing ${noun.plural}`, tone: 'muted' }
  }
  return job.state === 'failed' ? { text: `${noun.title} import failed`, tone: 'danger' } : null
}

export function githubImportsSummary(github: GitHubConnectionResponse) {
  const count = github.run_import_count
  const statuses = [
    importStatus(github.run_import, { plural: 'runs', singular: 'run', title: 'Run' }),
    importStatus(github.issue_import, { plural: 'issues', singular: 'issue', title: 'Issue' }),
  ].filter((status): status is GitHubImportStatus => status !== null)
  return { runs: count === 1 ? '1 recent run' : `${count} recent runs`, statuses }
}
