import type { GitHubWorkflowNamesResponse, GitHubWorkflowRunListResponse } from '@/api/types.generated'
import { createRepoResource } from '../repo-detail/repo-resource'
import { githubWorkflowNamesResource } from './github-workflow-names-resource'
import { githubWorkflowRunsIdentity, githubWorkflowRunsResource } from './github-workflow-runs-resource'

export type RunsPage =
  | { kind: 'github'; github: GitHubWorkflowRunListResponse; names: GitHubWorkflowNamesResponse }
  | { kind: 'not-connected'; configured: boolean }
  | { kind: 'denied' }

export const runsPageResource = createRepoResource<RunsPage>({
  name: 'runsPage',
  invalidatedBy: ['repository'],
  maxEntries: 12,
  maxWeight: 2 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

export function seedGitHubWorkflowRuns(
  scope: string,
  runs: GitHubWorkflowRunListResponse,
  names: GitHubWorkflowNamesResponse,
) {
  const identity = githubWorkflowRunsIdentity(scope, null)
  const cached = githubWorkflowRunsResource.getSnapshot(identity)
  if (!cached.pending && (cached.value === null || (cached.stale && cached.value.pages === 1))) {
    githubWorkflowRunsResource.write(identity, { list: runs, pages: 1 })
  }
  const cachedNames = githubWorkflowNamesResource.getSnapshot(scope)
  if (!cachedNames.pending && (cachedNames.value === null || cachedNames.stale)) {
    githubWorkflowNamesResource.write(scope, names)
  }
}
