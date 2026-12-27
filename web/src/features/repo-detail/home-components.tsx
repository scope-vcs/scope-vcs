import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { PendingSurface } from '@/components/pending-surface'
import { ScopeMark } from '@/components/scope-logo'
import { RelativeTimestamp } from '@/components/timestamp'
import { Button } from '@/components/ui/button'
import { TextSkeleton } from '@/components/ui/skeleton'
import { useHistoryFeed } from '@/features/history/history-feed'
import { historyCommitTitle } from '@/features/history/history-row-labels'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { RequestIndexRow } from '@/features/requests/workspace/request-index'
import { requestQueueIdentity } from '@/features/requests/workspace/request-queue-cache'
import { useRequestQueue } from '@/features/requests/workspace/use-request-queue'
import { requestQueueLoaders } from '@/routes/-request-workspace-actions'
import { useAuth } from '@clerk/tanstack-react-start'
import { Link, useLocation } from '@tanstack/react-router'
import { ChevronRight, FolderOpen, History } from 'lucide-react'
import { useCallback, useMemo, useState } from 'react'
import { useRepoScope } from './repo-layout-context'
import { homeRunsResource } from './repo-appearance-resources'
import { canShowHomeRuns, loadHomeRuns } from './repo-home-data'
import { ReadmeSkeleton } from './repository-code-skeletons'
import { RepositoryFileContent } from './repository-file-content'
import { useRepoFileSummary, useSelectedRepoFile } from './use-repo-code-resources'
import { useViewingAs } from './use-viewing-as'
import { useCachedResource } from '@/lib/use-cached-resource'
import { githubRunResult } from '../runs/github-run-status'
import type { HomeElement } from './home-layout'
import { SharedLayoutComponent } from './shared-layout-component'
import { isSharedLayoutComponent } from './shared-layout-components'

const MAIN = { kind: 'main' } as const
const heading = 'flex items-center gap-2 border-b border-border pb-2 text-sm font-semibold'
type HomeProps = { params: RepoParams; repo: ReadableRepoSummary }

type Options = Pick<HomeElement, 'limit' | 'filter'>

export function HomeComponent({ params, repo, node }: HomeProps & { node: HomeElement }) {
  const { view } = useViewingAs()
  const { filter, limit, tag } = node
  const shared = tag.slice('scope-'.length)
  if (isSharedLayoutComponent(shared)) return <SharedLayoutComponent name={shared} />
  switch (tag) {
    case 'scope-description': return repo.description && <p className="max-w-[65ch] text-[15px] leading-6 wrap-anywhere">{repo.description}</p>
    case 'scope-readme': return <HomeReadme params={params} repo={repo} />
    case 'scope-files':
    case 'scope-shortcuts': return <HomeFiles params={params} repo={repo} shortcuts={tag === 'scope-shortcuts'} />
    case 'scope-requests': return <HomeRequests params={params} repo={repo} filter={filter} limit={limit} />
    case 'scope-updates': return <RecentUpdates params={params} limit={limit} />
    case 'scope-runs': return canShowHomeRuns(repo, view)
      ? <HomeRuns params={params} repo={repo} filter={filter} limit={limit} /> : null
  }
  return null
}

function HomeFiles({ params, repo, shortcuts }: HomeProps & { shortcuts: boolean }) {
  const { reader, view } = useViewingAs()
  const summary = useRepoFileSummary({ params, repo })
  const files = summary.value?.file_count
  if (shortcuts) return <RepositoryShortcuts files={files} open={reader === view ? repo.open_request_count : undefined} params={params} />
  if (summary.error) return <Retry message="Files unavailable." retry={summary.retry} />
  return (
    <Link className="text-sm underline underline-offset-4" params={params} to="/$owner/$repo/code">
      {files === undefined ? 'Files' : `${files} ${files === 1 ? 'file' : 'files'}`}
    </Link>
  )
}

function HomeReadme({ params, repo }: HomeProps) {
  const hash = useLocation({ select: (location) => location.hash })
  const [expanded, setExpanded] = useState(Boolean(hash))
  const summary = useRepoFileSummary({ params, repo })
  const selectedPath = summary.value?.landing_path ?? null
  const file = useSelectedRepoFile({ enabled: expanded, params, repo, selectedPath, version: MAIN })
  return (
    <>
      {summary.error && <Retry message="Files unavailable." retry={summary.retry} />}
      {selectedPath && (
        <details className="group border-t" onToggle={(event) => setExpanded(event.currentTarget.open)} open={expanded}>
          <summary className="flex min-h-12 cursor-pointer list-none items-center gap-2 text-sm font-medium text-muted-foreground hover:text-foreground [&::-webkit-details-marker]:hidden">
            <ChevronRight aria-hidden className="size-3.5 group-open:rotate-90" /> README
          </summary>
          {expanded && (
            <section aria-label="Repository README" className="min-w-0 [--preview-height:max(20rem,calc(100dvh-var(--app-topbar)-4rem))]">
              {file.error && <Retry message="README unavailable." retry={file.retry} />}
              {file.value ? (
                <RepositoryFileContent file={file.value} htmlMode="preview" params={params} version={MAIN} />
              ) : !file.error && (
                <PendingSurface label="Loading repository README" onRetry={file.retry}><ReadmeSkeleton /></PendingSurface>
              )}
            </section>
          )}
        </details>
      )}
    </>
  )
}

const shortcut = 'group relative flex min-w-0 flex-col items-center gap-2 rounded-md text-center text-xs text-muted-foreground hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring sm:text-sm'
const icon = 'flex size-12 items-center justify-center rounded-xl border bg-card text-foreground transition-colors group-hover:bg-secondary sm:size-14'

function RepositoryShortcuts({ files, open, params }: { files?: number; open?: number; params: RepoParams }) {
  const search = useRepositorySearch()
  return (
    <div className="relative my-8 grid grid-cols-3 items-start justify-items-center sm:my-10">
      <svg aria-hidden className="pointer-events-none absolute top-4 left-1/6 h-4 w-2/3 sm:top-5">
        <line className="stroke-border-strong" strokeDasharray="3 4" x2="100%" y1="8" y2="8" />
        <circle className="fill-success motion-reduce:hidden" cy="8" r="4">
          <animate attributeName="cx" dur="3s" keyTimes="0;.4;.55;1" values="0%;50%;50%;100%" />
        </circle>
      </svg>
      <Link className={shortcut} params={params} to="/$owner/$repo/code">
        <span className={icon}><FolderOpen aria-hidden className="size-5 sm:size-6" /></span>
        {files === undefined ? 'Files' : `${files} ${files === 1 ? 'file' : 'files'}`}
      </Link>
      <Link className={shortcut} params={params} to="/$owner/$repo/requests">
        <span className="flex size-12 items-center justify-center rounded-xl bg-success transition-colors group-hover:bg-success-strong sm:size-14">
          <ScopeMark className="size-6 bg-success-foreground" />
        </span>
        {open === undefined ? 'Requests' : `${open} open ${open === 1 ? 'request' : 'requests'}`}
      </Link>
      <button className={shortcut} onClick={() => search.open('updates')} type="button">
        <span className={icon}><History aria-hidden className="size-5 sm:size-6" /></span>
        Updates
      </button>
    </div>
  )
}

export function useHomeQueue({ params, repo, filter }: HomeProps & Options) {
  const { isSignedIn } = useAuth()
  const scope = useRepoScope(repo)
  const { view } = useViewingAs()
  const identity = scope && (isSignedIn || !filter) ? requestQueueIdentity(scope, view) : null
  const loaders = useMemo(() => requestQueueLoaders(params, view, null), [params, view])
  const queue = useRequestQueue(scope, identity, String(repo.change_version), loaders)
  return { identity, queue }
}

function HomeRequests({ params, repo, filter, limit = 4 }: HomeProps & Options) {
  const { identity, queue } = useHomeQueue({ params, repo, filter })
  const pages = queue.value?.pages
  const items = filter ? pages?.active.requests.filter((item) => item.attention.group === 'needs_you')
    : pages && [...pages.active.requests, ...pages.unclaimed.requests, ...pages.set_aside.requests]
  const more = pages && (pages.active.next_cursor ?? (!filter && (pages.unclaimed.next_cursor ?? pages.set_aside.next_cursor)))
  if (!identity || (filter && !queue.error && items?.length === 0)) return null
  return (
    <section>
      <h2 className={heading}>
        {filter ? 'Needs me' : 'Requests'}
        {items && <span className="text-xs font-normal text-muted-foreground">{items.length}{more && '+'}</span>}
      </h2>
      {queue.status === 'loading' && <TextSkeleton className="my-3" length="long" />}
      {queue.error && <Retry message="Couldn’t load requests." retry={queue.retry} />}
      {!items?.length && !queue.error && pages && <p className="mt-3 text-sm text-muted-foreground">No active requests.</p>}
      {items?.slice(0, limit).map((item) => <RequestIndexRow item={item} key={item.request.id} params={params} />)}
    </section>
  )
}

const UPDATE_SKELETONS = ['long', 'medium', 'xlong'] as const

function RecentUpdates({ params, limit = 3 }: { params: RepoParams } & Options) {
  const { view } = useViewingAs()
  const { resource } = useHistoryFeed({ feed: 'updates', params, view })
  return (
    <section>
      <h2 className={heading}>What changed</h2>
      {resource.status === 'loading' && Array.from({ length: limit }, (_, row) => (
        <div className="flex min-h-11 items-center gap-3 py-2.5 sm:gap-4" key={row}>
          <span className="w-24 shrink-0"><TextSkeleton length="short" size="meta" /></span>
          <TextSkeleton length={UPDATE_SKELETONS[row % UPDATE_SKELETONS.length]} />
        </div>
      ))}
      {resource.error && <Retry message="Couldn’t load updates." retry={resource.retry} />}
      {resource.value?.entries.length === 0 && <p className="mt-3 text-sm text-muted-foreground">No changes visible in this view.</p>}
      {resource.value?.entries.slice(0, limit).map((entry) => (
        <Link
          className="-mx-2 flex min-h-11 items-baseline gap-3 rounded-md px-2 py-2.5 text-sm hover:bg-secondary focus-visible:outline-2 focus-visible:outline-ring sm:gap-4"
          key={entry.id}
          params={{ ...params, entryId: entry.source_id }}
          to="/$owner/$repo/updates/$entryId"
        >
          <span className="w-24 shrink-0 text-xs text-muted-foreground">
            {entry.occurred_at_unix !== null && <RelativeTimestamp value={entry.occurred_at_unix} />}
          </span>
          <span className="line-clamp-2 wrap-anywhere">{historyCommitTitle(entry)}</span>
        </Link>
      ))}
    </section>
  )
}

export function Retry({ message, retry }: { message: string; retry: () => void }) {
  return (
    <div className="flex items-center gap-2 py-2 text-sm text-muted-foreground" role="alert">
      {message} <Button onClick={retry} size="sm" type="button" variant="secondary">Retry</Button>
    </div>
  )
}

function HomeRuns({ params, repo, limit = 4, filter }: HomeProps & Options) {
  const scope = useRepoScope(repo)
  const page = useCachedResource({
    fallbackError: 'Runs are unavailable.',
    identity: scope,
    load: useCallback((signal: AbortSignal) => loadHomeRuns(params, signal), [params]),
    resource: homeRunsResource,
  })
  const error = page.error ? <Retry message="Runs unavailable." retry={page.retry} /> : null
  if (!page.value) return error ?? <TextSkeleton length="long" />
  if (!page.value.github) return null
  const runs = page.value.github.workflow_runs.filter(run => !filter || githubRunResult(run.status, run.conclusion).state === 'failed')
  return (
    <section>
      <h2 className={heading}>{filter ? 'Recent failures' : 'Recent runs'}</h2>
      {error}
      {runs.length === 0 && <p className="mt-3 text-sm text-muted-foreground">{filter ? 'No failures in recent runs.' : 'No recent runs.'}</p>}
      {runs.slice(0, limit).map(run => (
        <Link className="flex min-h-11 items-center justify-between gap-3 text-sm hover:underline" key={run.id}
          params={{ ...params, runId: String(run.id) }} to="/$owner/$repo/runs/$runId">
          <span className="wrap-anywhere">{run.workflow_name}</span>
          <span className="text-xs text-muted-foreground">{githubRunResult(run.status, run.conclusion).label}</span>
        </Link>
      ))}
    </section>
  )
}
