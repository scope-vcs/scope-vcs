import { createRepoResource, repoResourceKey } from './repo-resource'
import type {
  HistoryEntrySummaryResponse,
  ViewId,
} from '../../api/types.generated'

type RepositoryActivity = {
  view: ViewId
  entry: HistoryEntrySummaryResponse | null
  head_oid: string | null
}

export const repositoryActivityResource = createRepoResource<RepositoryActivity>({
  name: 'repositoryActivity',
  invalidatedBy: ['content'],
  affectedBy: ({ versionFollows }) => !versionFollows,
  maxEntries: 16,
  maxWeight: 1024 * 1024,
  weightOf: (value) => JSON.stringify(value).length * 2,
})

export function repositoryActivityIdentity(scope: string, view: ViewId) {
  return repoResourceKey(scope, view)
}
