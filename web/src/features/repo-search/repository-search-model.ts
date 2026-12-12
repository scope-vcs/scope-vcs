import type {
  HistoryEntrySummaryResponse,
  HistoryFeed,
  RepoFileResponse,
  RequestBacklogItemResponse,
  RequestQueueItemResponse,
} from '../../api/types.generated'
import { displayRouteFilePath } from '../../lib/route-file'
import type { RepositoryVersion } from '../repo-detail/repository-version'

export type RepositorySearchFilter = 'all' | 'requests' | 'asks' | 'updates' | 'visibility' | 'files'

export type RepositorySearchResults = {
  asks: RequestBacklogItemResponse[]
  asksTotal: number
  history: HistoryEntrySummaryResponse[]
  requests: RequestQueueItemResponse[]
}

export type RepositorySearchRow =
  | { id: string; kind: 'main' }
  | { id: string; kind: 'request'; item: RequestQueueItemResponse }
  | { id: string; kind: 'ask'; item: RequestBacklogItemResponse }
  | { id: string; kind: 'history'; entry: HistoryEntrySummaryResponse }
  | { id: string; kind: 'file'; path: string }

type RepositorySearchGroup = {
  id: string
  label: string
  rows: RepositorySearchRow[]
  total: number
}

const SUMMARY_LIMIT = 5
const FILTERED_LIMIT = 30

export function isCodeUpdate(entry: Pick<HistoryEntrySummaryResponse, 'kind'>) {
  return entry.kind === 'push' || entry.kind === 'merged_request'
}

export function repositorySearchIncludesAsks(filter: RepositorySearchFilter, query: string) {
  return filter === 'asks' || (filter === 'all' && query.trim() !== '')
}

export function repositorySearchFeed(filter: RepositorySearchFilter): HistoryFeed {
  if (filter === 'updates') return 'updates'
  return filter === 'visibility' ? 'visibility' : 'all'
}

function repositoryFilesLabel(version: RepositoryVersion) {
  if (version.kind === 'request') return 'Files in this request'
  if (version.kind === 'update') return 'Files at this update'
  return 'Files on main'
}

export function repositorySearchGroups({
  filter,
  files,
  query,
  results,
  version,
}: {
  filter: RepositorySearchFilter
  files: readonly RepoFileResponse[]
  query: string
  results: RepositorySearchResults
  version: RepositoryVersion
}): RepositorySearchGroup[] {
  const needle = query.trim().toLowerCase()
  const limit = filter === 'all' ? SUMMARY_LIMIT : FILTERED_LIMIT
  const groups: RepositorySearchGroup[] = []
  const requests = results.requests.map((item): RepositorySearchRow => ({
    id: `request:${item.request.id}`,
    item,
    kind: 'request',
  }))
  const showsMain = filter === 'all' && (!needle || 'main'.includes(needle))

  if (filter === 'all' || filter === 'requests') {
    groups.push({
      id: 'requests',
      label: needle || filter === 'requests' ? 'Requests' : 'Versions',
      rows: [
        ...(showsMain ? [{ id: 'main', kind: 'main' } as const] : []),
        ...(filter === 'all' ? requests.slice(0, limit) : requests),
      ],
      total: requests.length + (showsMain ? 1 : 0),
    })
  }
  if (repositorySearchIncludesAsks(filter, needle)) {
    const listed = new Set(filter === 'all' ? results.requests.slice(0, limit).map((item) => item.request.id) : [])
    const asks = results.asks.filter((item) => !listed.has(item.id))
    groups.push({
      id: 'asks',
      label: 'Asks',
      rows: (filter === 'all' ? asks.slice(0, limit) : asks).map((item) => ({ id: `ask:${item.id}`, item, kind: 'ask' })),
      total: Math.max(0, results.asksTotal - (results.asks.length - asks.length)),
    })
  }
  if (filter === 'all' || filter === 'updates' || filter === 'visibility') {
    const history = results.history.map((entry): RepositorySearchRow => ({
      entry,
      id: `history:${entry.source_id}`,
      kind: 'history',
    }))
    groups.push({
      id: 'history',
      label: 'History',
      rows: filter === 'all' ? history.slice(0, limit) : history,
      total: history.length,
    })
  }
  if (filter === 'files' || (filter === 'all' && needle)) {
    const { shown, total } = matchingRepositoryFiles(files, query.trim())
    groups.push({
      id: 'files',
      label: repositoryFilesLabel(version),
      rows: shown.slice(0, limit).map((file) => ({
        id: `file:${file.path}`,
        kind: 'file',
        path: displayRouteFilePath(file.path),
      })),
      total,
    })
  }
  return groups.filter((group) => group.rows.length > 0)
}

type RepositoryPath = { path: string }

const REPOSITORY_FILE_MATCH_LIMIT = 100

function matchingRepositoryFiles<T extends RepositoryPath>(files: readonly T[], query: string) {
  const needle = query.trim().toLowerCase()
  const matches = files.filter((file) => {
    const path = displayRouteFilePath(file.path)
    if (query === './') return !path.includes('/')
    if (query.startsWith('./')) return path.startsWith(query.slice(2))
    return path.toLowerCase().includes(needle)
  })
  return { shown: matches.slice(0, REPOSITORY_FILE_MATCH_LIMIT), total: matches.length }
}
