import type {
  HistoryEntrySummaryResponse,
  HistoryFeed,
  RequestBacklogItemResponse,
  RequestQueueItemResponse,
} from '../../api/types.generated'
import type { RepoListedFile } from '../../api/types'
import { displayRouteFilePath } from '../../lib/route-file'

export type RepositorySearchFilter = 'all' | 'versions' | 'updates' | 'visibility' | 'requests'

export type RepositorySearchResults = {
  asks: RequestBacklogItemResponse[]
  history: HistoryEntrySummaryResponse[]
  requests: RequestQueueItemResponse[]
}

export type RepositorySearchRow =
  | { id: string; kind: 'main' }
  | { id: string; kind: 'request'; item: RequestQueueItemResponse }
  | { id: string; kind: 'ask'; item: RequestBacklogItemResponse }
  | { id: string; kind: 'history'; entry: HistoryEntrySummaryResponse }
  | { id: string; kind: 'file'; path: string }

export function isCodeUpdate(entry: Pick<HistoryEntrySummaryResponse, 'kind'>) {
  return entry.kind === 'push' || entry.kind === 'merged_request'
}

export function repositorySearchFeed(filter: RepositorySearchFilter): HistoryFeed {
  if (filter === 'updates' || filter === 'versions') return 'updates'
  return filter === 'visibility' ? 'visibility' : 'all'
}

const RECENT_PER_KIND = 3
const STOP_WORDS = new Set(['a', 'an', 'and', 'the', 'of', 'to', 'in', 'on', 'for', 'up', 'is', 'it', 'by', 'with', 'from'])

function fileScorer(search: string) {
  if (search === './') return (path: string) => path.includes('/') ? 0 : 620
  if (search.startsWith('./')) {
    const prefix = search.slice(2)
    return (path: string) => path === prefix ? 1300 : path.startsWith(prefix) ? 620 : 0
  }
  const needle = search.toLowerCase()
  const words = needle.match(/[\p{L}\p{N}]+/gu) ?? []
  const meaningful = words.filter((word) => !STOP_WORDS.has(word))
  const terms = (meaningful.length ? meaningful : words).map((word) => word.length > 4 ? word.replace(/(ing|s)$/, '') : word)
  return (path: string) => fileScore(path, needle, terms)
}

function fileScore(original: string, needle: string, terms: string[]) {
  const path = original.toLowerCase()
  if (path === needle) return 1300
  if (path.includes(needle)) {
    const base = path.slice(path.lastIndexOf('/') + 1)
    if (base === needle) return 1200
    if (base.startsWith(needle)) return base.lastIndexOf('.') === needle.length ? 1150 : 860
    return base.includes(needle) ? 800 : 620
  }
  if (terms.length < 2 || !terms.every((term) => path.includes(term))) return 0
  const words = path.split(/[^\p{L}\p{N}]+/u)
  const expanded = original.replace(/(?<=[\p{Ll}\p{N}])(?=\p{Lu})|(?<=\p{Lu})(?=\p{Lu}\p{Ll})/gu, ' ')
  if (expanded !== original) words.push(...expanded.toLowerCase().split(/[^\p{L}\p{N}]+/u))
  return terms.every((term) => words.some((word) => word.startsWith(term))) ? 560 : 0
}

export function repositorySearchRows({
  files,
  query,
  results,
  filter,
  limit,
}: {
  files: readonly RepoListedFile[]
  query: string
  results: RepositorySearchResults
  filter: RepositorySearchFilter
  limit: number
}): { rows: RepositorySearchRow[]; total: number } {
  const search = query.trim()
  const needle = search.toLowerCase()
  const handle = needle.replace(/\s+/g, '-')
  const recent = filter === 'all' && !needle
  const ranked: { row: RepositorySearchRow; score: number }[] = []
  let total = 0

  function add(row: RepositorySearchRow, score: number) {
    total++
    const last = ranked.at(-1)
    if (limit <= 0 || (ranked.length === limit && last && score <= last.score)) return
    const index = ranked.findIndex((match) => match.score < score)
    if (index === -1) ranked.push({ row, score })
    else ranked.splice(index, 0, { row, score })
    if (ranked.length > limit) ranked.pop()
  }

  function requestScore(item: { title: string; handle: string }) {
    if (!needle) return 900
    const title = item.title.toLowerCase()
    const name = item.handle.toLowerCase()
    if (name === handle || title === needle) return 1100
    return title.includes(needle) || name.includes(handle) ? 900 : 300
  }

  const versions = filter === 'versions'
  if ((filter === 'all' || versions) && 'main'.startsWith(needle)) {
    add({ id: 'main', kind: 'main' }, !needle || needle === 'main' ? 2000 : 920)
  }
  if (filter === 'all' || filter === 'requests' || versions) {
    const requests = [...results.requests].sort((a, b) => b.request.updated_at_unix - a.request.updated_at_unix)
    for (const item of recent ? requests.slice(0, RECENT_PER_KIND) : requests) {
      if (versions && !item.request.change) continue
      add({ id: `request:${item.request.id}`, kind: 'request', item }, requestScore(item.request))
    }
  }
  if (filter !== 'requests') {
    for (const entry of recent ? results.history.slice(0, RECENT_PER_KIND) : results.history) {
      if (filter !== 'all' && isCodeUpdate(entry) !== (filter === 'updates' || versions)) continue
      add({ id: `history:${entry.source_id}`, kind: 'history', entry }, 400)
    }
  }
  if (filter === 'all' && needle) {
    const listed = new Set(results.requests.map((item) => item.request.id))
    for (const item of results.asks) {
      if (!listed.has(item.id)) add({ id: `ask:${item.id}`, kind: 'ask', item }, requestScore(item) - 60)
    }
    const scoreFile = fileScorer(search)
    for (const file of files) {
      const path = displayRouteFilePath(file.path)
      const score = scoreFile(path)
      if (score) add({ id: `file:${file.path}`, kind: 'file', path }, score - Math.min(path.length, 200) * 0.15)
    }
  }
  return { rows: ranked.map(({ row }) => row), total }
}
