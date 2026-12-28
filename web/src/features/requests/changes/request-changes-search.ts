import { parseRouteFilePathSearch } from '@/lib/route-file'

export type RequestChangesSearch = {
  comparison?: 'request' | 'push' | 'commit'
  commit?: string
  path?: string
  revision?: string
}

export function parseRequestChangesSearch(search: Record<string, unknown>): RequestChangesSearch {
  return {
    comparison: search.comparison === 'push' ? 'push' : search.comparison === 'commit' ? 'commit' : search.comparison === 'request' ? 'request' : search.commit ? 'commit' : undefined,
    commit: searchText(search.commit),
    path: parseRouteFilePathSearch(search.path),
    revision: searchText(search.revision),
  }
}

function searchText(value: unknown) {
  return typeof value === 'string' && value.trim() ? value.trim() : undefined
}
