import type { ReadableRepoSummary, RepoParams } from '@/api/types'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { PageContent } from '@/components/page-header'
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
import { ArrowRight, ChevronRight, FolderOpen, History } from 'lucide-react'
import { useMemo, useState } from 'react'
import { useRepoScope, useRepoViews } from './repo-layout-context'
import { ReadmeSkeleton } from './repository-code-skeletons'
import { RepositoryFileContent } from './repository-file-content'
import { useRepoCodeResources } from './use-repo-code-resources'
import { RepoViewingAsPicker, useViewingAs } from './use-viewing-as'
import { ViewingAsStatus } from './viewing-as-picker'

const MAIN = { kind: 'main' } as const
const heading = 'flex items-center gap-2 border-b border-border pb-2 text-sm font-semibold'
type HomeProps = { params: RepoParams; repo: ReadableRepoSummary }

export function RepoHomePage({ params, repo }: HomeProps) {
  if (repo.lifecycle_state !== 'Ready') {
    return (
      <PageContent>
        <h1 className="page-title">Waiting for the first push</h1>
        {repo.access.actor === 'Owner' ? (
          <div className="mt-4 space-y-4 text-sm">
            <p>Commit your changes and keep the default visibility rules for the first push.</p>
            <CopyableCodeBlock copyLabel="Copy visibility command" value="scope visibility show" />
            <CopyableCodeBlock copyLabel="Copy first push command" value="scope push --main" />
          </div>
        ) : <p className="mt-3 text-sm text-muted-foreground">The owner hasn’t published any files yet.</p>}
      </PageContent>
    )
  }
  return <RepositoryOverview params={params} repo={repo} />
}

function RepositoryOverview({ params, repo }: HomeProps) {
  const { options, reader, view } = useViewingAs()
  const views = useRepoViews()
  const hash = useLocation({ select: (location) => location.hash })
  const [expanded, setExpanded] = useState(Boolean(hash))
  const { content, file, selectedPath } = useRepoCodeResources({
    file: null, loadFile: expanded, params, repo, version: MAIN,
  })
  const fileCount = content.value?.files.length
  return (
    <PageContent>
      <div className="flex items-center justify-between gap-3">
        <h1 className="page-title min-w-0">{repo.name}</h1>
        <div className="flex max-w-[45%] shrink-0 items-center [&>button]:min-w-0 [&>button]:shrink">
          {options.length > 1 ? <RepoViewingAsPicker compact /> : <ViewingAsStatus name={views.name(view)} />}
        </div>
      </div>
      {repo.description && <p className="mt-4 max-w-[65ch] text-[15px] leading-6 wrap-anywhere">{repo.description}</p>}
      <RepositoryShortcuts files={fileCount} open={reader === view ? repo.open_request_count : undefined} params={params} />
      <div className="space-y-7">
        <NeedsMe params={params} repo={repo} />
        <RecentUpdates params={params} />
        <Button asChild size="sm" variant="secondary">
          <Link params={params} to="/$owner/$repo/requests">All requests <ArrowRight /></Link>
        </Button>
        {content.error && <Retry message="Files unavailable." retry={content.retry} />}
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
      </div>
    </PageContent>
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

function NeedsMe({ params, repo }: HomeProps) {
  const { isSignedIn } = useAuth()
  const scope = useRepoScope(repo)
  const { view } = useViewingAs()
  const identity = scope && isSignedIn ? requestQueueIdentity(scope, view) : null
  const loaders = useMemo(() => requestQueueLoaders(params, view, null), [params, view])
  const queue = useRequestQueue(scope, identity, String(repo.change_version), loaders)
  const active = queue.value?.pages.active
  const needs = active?.requests.filter((item) => item.attention.group === 'needs_you')
  if (!identity || (!queue.error && needs?.length === 0)) return null
  return (
    <section>
      <h2 className={heading}>
        Needs me
        {needs && <span className="text-xs font-normal text-muted-foreground">{needs.length}{active?.next_cursor && '+'}</span>}
      </h2>
      {queue.status === 'loading' && <TextSkeleton className="my-3" length="long" />}
      {queue.error && <Retry message="Couldn’t load requests." retry={queue.retry} />}
      {needs?.slice(0, 4).map((item) => <RequestIndexRow item={item} key={item.request.id} params={params} />)}
    </section>
  )
}

const UPDATE_SKELETONS = ['long', 'medium', 'xlong'] as const

function RecentUpdates({ params }: { params: RepoParams }) {
  const { view } = useViewingAs()
  const { resource } = useHistoryFeed({ feed: 'updates', params, view })
  return (
    <section>
      <h2 className={heading}>What changed</h2>
      {resource.status === 'loading' && UPDATE_SKELETONS.map((length) => (
        <div className="flex min-h-11 items-center gap-3 py-2.5 sm:gap-4" key={length}>
          <span className="w-24 shrink-0"><TextSkeleton length="short" size="meta" /></span>
          <TextSkeleton length={length} />
        </div>
      ))}
      {resource.error && <Retry message="Couldn’t load updates." retry={resource.retry} />}
      {resource.value?.entries.length === 0 && <p className="mt-3 text-sm text-muted-foreground">No changes visible in this view.</p>}
      {resource.value?.entries.slice(0, 3).map((entry) => (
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

function Retry({ message, retry }: { message: string; retry: () => void }) {
  return (
    <div className="flex items-center gap-2 py-2 text-sm text-muted-foreground" role="alert">
      {message} <Button onClick={retry} size="sm" type="button" variant="secondary">Retry</Button>
    </div>
  )
}
