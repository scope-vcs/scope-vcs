import type { GitHubWorkflowRunsResponse, ThemeResponse } from '../../api/types.generated'
import type { Layer } from '../appearance/theme'
import type { parseHome } from './home-layout'
import { createRepoResource } from './repo-resource'
import { discardOnRefreshError } from './repo-resource-fetch'

export const homeResource = createRepoResource<{
  layout: ReturnType<typeof parseHome> | null
  dailyMerges?: Record<string, number> | null
}>({
  name: 'home',
  invalidatedBy: ['home'],
  dropsValueOn: discardOnRefreshError,
})

export const homeRunsResource = createRepoResource<GitHubWorkflowRunsResponse>({
  name: 'homeRuns',
  invalidatedBy: ['repository', 'checks'],
  dropsValueOn: discardOnRefreshError,
  maxWeight: 2 * 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

export const themeResource = createRepoResource<ThemeResponse & { loadedAt: number; layer?: Layer }>({
  name: 'theme',
  invalidatedBy: ['theme'],
  affectedBy: (change, [target]) => !change.themeTarget || change.themeTarget === target,
  dropsValueOn: discardOnRefreshError,
})
