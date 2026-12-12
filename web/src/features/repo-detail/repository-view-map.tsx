import type { ReadableRepoSummary, RepoContent, RepoParams } from '@/api/types'
import type { ViewId } from '@/api/types.generated'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { displayRouteFilePath } from '@/lib/route-file'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadRepoSettingsData } from '@/routes/-repo-settings-actions'
import { Link } from '@tanstack/react-router'
import { Folder, Globe, UserRound } from 'lucide-react'
import { useCallback, useMemo, useState } from 'react'
import { useRepoScope, useRepoViews } from './repo-layout-context'
import { repoSettingsResource } from './repo-settings-resource'

type ViewProps = { params: RepoParams; repo: ReadableRepoSummary; view: ViewId }
const ROW_LIMIT = 6

export function RepositoryViewMap({ files, manage, params, repo, view }: ViewProps & {
  files: RepoContent['files']
  manage: boolean
}) {
  const [expanded, setExpanded] = useState(false)
  const search = useRepositorySearch()
  const paths = useMemo(() => {
    const folders = new Map<string, number>()
    for (const file of files) {
      const path = displayRouteFilePath(file.path)
      const folder = path.slice(0, path.indexOf('/') + 1)
      folders.set(folder, (folders.get(folder) ?? 0) + 1)
    }
    return [...folders].sort(([a], [b]) => a.localeCompare(b))
  }, [files])
  if (!files.length) return <p className="py-6 text-sm text-muted-foreground">No files are visible in this view.</p>
  const shown = expanded ? paths : paths.slice(0, ROW_LIMIT)
  const folders = (
    <section className="min-w-0">
      <h2 className="mb-2 text-sm font-medium text-muted-foreground">Included paths</h2>
      {shown.map(([folder, count]) => (
        <button
          className="flex h-11 w-full items-center gap-2 border-t border-border text-left hover:text-success-strong hover:underline"
          key={folder}
          onClick={() => search.open('files', './' + folder)}
          type="button"
        >
          <Folder className="size-4 shrink-0 text-muted-foreground" />
          <span className="min-w-0 truncate font-mono text-sm" title={folder}>{folder || 'Repository root'}</span>
          <span className="ml-auto shrink-0 text-xs tabular-nums text-muted-foreground">{count} {count === 1 ? 'file' : 'files'}</span>
        </button>
      ))}
      {paths.length > ROW_LIMIT && (
        <button className="py-2 text-sm font-medium hover:underline" onClick={() => setExpanded(!expanded)} type="button">
          {expanded ? 'Show fewer paths' : `Show all ${paths.length} paths`}
        </button>
      )}
    </section>
  )
  return manage ? (
    <ReaderMap params={params} repo={repo} rows={shown.length} view={view}>{folders}</ReaderMap>
  ) : folders
}

function ReaderMap({ children, params, repo, rows, view }: ViewProps & {
  children: React.ReactNode
  rows: number
}) {
  const views = useRepoViews()
  const isPublic = view === views.anyone
  const scope = useRepoScope(repo)
  const { owner, repo: repoName } = params
  const load = useCallback(
    (signal: AbortSignal) => loadRepoSettingsData({ owner, repo: repoName }, signal),
    [owner, repoName],
  )
  const settings = useCachedResource({
    identity: isPublic ? null : scope,
    resource: repoSettingsResource,
    load,
    fallbackError: 'Member list unavailable.',
  })
  const members = settings.value?.collaboration?.members
  const readers = isPublic
    ? [{ name: 'Anyone', role: 'Public access' }]
    : [
        { name: '@' + repo.owner_handle, role: 'Owner' },
        ...(members ?? []).filter(({ permissions }) => views.mayRead(permissions.view, view))
          .map(({ handle, permissions }) => ({ name: '@' + handle, role: views.name(permissions.view) })),
      ]
  const visible = readers.slice(0, ROW_LIMIT)
  return (
    <div className="grid gap-y-6 md:grid-cols-[minmax(0,1fr)_22%_minmax(0,1fr)]">
      {children}
      <ViewConnections paths={rows} readers={visible.length} />
      <section className="min-w-0">
        <h2 className="mb-2 text-sm font-medium text-muted-foreground">Who can read this view</h2>
        {visible.map(({ name, role }) => (
          <div className="flex h-11 items-center gap-2 border-t border-border text-sm" key={name}>
            {isPublic ? <Globe className="size-4 text-success-strong" /> : <UserRound className="size-4 shrink-0 text-muted-foreground" />}
            <span className="truncate" title={name}>{name}</span>
            <span className="ml-auto max-w-1/2 truncate text-xs text-muted-foreground" title={role}>{role}</span>
          </div>
        ))}
        {!isPublic && !members && <p className="text-xs text-muted-foreground">{settings.status === 'loading' ? 'Loading members…' : 'Member list unavailable.'}</p>}
        <Link className="inline-block py-2 text-sm font-medium hover:underline" params={params} search={{ section: 'views' }} to="/$owner/$repo/settings">
          {readers.length > visible.length ? `See all ${readers.length} readers` : 'Manage access'}
        </Link>
      </section>
    </div>
  )
}

function ViewConnections({ paths, readers }: { paths: number; readers: number }) {
  const left = Math.min(paths, ROW_LIMIT)
  const height = 44 * Math.max(left, readers)
  const mid = height / 2
  return (
    <svg aria-hidden="true" className="mt-7 hidden w-full px-4 text-success md:block" height={height} preserveAspectRatio="none" viewBox={`0 0 160 ${height}`}>
      {Array.from({ length: left + readers }, (_, i) => {
        const y = ((i < left ? i : i - left) + 0.5) * 44
        return <path d={i < left ? `M0 ${y} C40 ${y} 40 ${mid} 80 ${mid}` : `M80 ${mid} C120 ${mid} 120 ${y} 160 ${y}`} fill="none" key={i} opacity=".6" stroke="currentColor" strokeWidth="1.5" />
      })}
      <circle cx="80" cy={mid} fill="currentColor" r="4" />
    </svg>
  )
}
