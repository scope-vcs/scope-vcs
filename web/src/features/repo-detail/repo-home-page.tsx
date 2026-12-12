import type { ReadableRepoSummary, RepoContent, RepoParams } from '@/api/types'
import type { RepoLanguageResponse } from '@/api/types.generated'
import { PanelState } from '@/components/empty-state'
import { PageContent } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { RelativeTimestamp } from '@/components/timestamp'
import { useHistoryFeed } from '@/features/history/history-feed'
import { HistoryFeedState } from '@/features/history/history-feed-state'
import { historyCommitTitle, historyEntryCountLabel, historyEntryKindLabel } from '@/features/history/history-row-labels'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { useState } from 'react'
import { pushImpact } from './repo-member-permission-model'
import { RepositoryViewMap } from './repository-view-map'
import { RepositoryViewDependencies } from './repository-dependency-check'
import { Button } from '@/components/ui/button'
import type { CachedResource } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { ArrowRight, Code, Eye, FileQuestion, GitCommitHorizontal, TriangleAlert, UserPlus } from 'lucide-react'
import { CloneButton, RepoCloneDropdown } from './repo-clone-dropdown'
import { useRepoViews } from './repo-layout-context'
import { hasRepositoryAbout, RepositoryAbout } from './repository-about'
import { ReadmeSkeleton } from './repository-code-skeletons'
import { RepositoryLanguageBar } from './repository-language-bar'
import { RepositoryFileContent } from './repository-file-content'
import type { RepoFile } from './repo-file-highlight'
import { RepoViewingAsPicker, useViewingAs } from './use-viewing-as'
import { Entrance } from '@/components/entrance'

const MAIN = { kind: 'main' } as const

export function RepoHomePage({
  content,
  file,
  languages,
  params,
  repo,
  selectedPath,
}: {
  content: CachedResource<RepoContent>
  file: CachedResource<RepoFile>
  languages: readonly RepoLanguageResponse[] | null
  params: RepoParams
  repo: ReadableRepoSummary
  selectedPath: string | null
}) {
  const { options, view, reader } = useViewingAs()
  const views = useRepoViews()
  const [preview, setPreview] = useState(false)
  const manage = repo.access.can_manage_members && !preview
  const search = useRepositorySearch()
  const name = views.name(view)
  const files = content.value?.files
  const ready = repo.lifecycle_state === 'Ready'
  const publicView = view === views.anyone
  const updates = useHistoryFeed({ enabled: ready, feed: 'all', params, view })

  if (!ready) {
    return (
      <PageContent className="max-w-3xl">
        <h1 className="text-2xl font-semibold">Waiting for the first push</h1>
        {repo.access.actor === 'Owner' ? (
          <div className="mt-4 space-y-4 text-sm">
            <p>In the repository you initialized, check what each view shares. Commit your changes and keep the default visibility rules for the first push.</p>
            <CopyableCodeBlock copyLabel="Copy visibility command" value="scope visibility show" />
            <CopyableCodeBlock copyLabel="Copy first push command" value="scope push --main" />
            <p>After the push, select a view here to verify what others can read.</p>
          </div>
        ) : <p className="mt-3 text-sm text-muted-foreground">The owner hasn’t published any files yet.</p>}
      </PageContent>
    )
  }
  return (
    <PageContent className="max-w-5xl">
      <header className="flex flex-wrap items-start justify-between gap-4">
        <div className="min-w-0">
          <p className="mb-1 text-sm text-muted-foreground">{preview ? 'Preview of shared files' : 'Repository view'}</p>
          <h1 className="text-3xl font-semibold tracking-tight wrap-anywhere">
            {options.length > 1 ? <RepoViewingAsPicker heading /> : name}
          </h1>
          <p className="mt-2 text-sm text-muted-foreground">
            {publicView ? 'Anyone can read these files.' : view === views.full ? 'This view includes every file in the repository.' : 'Only files shared with this view are shown.'}
            {!manage && !preview && view === reader && repo.access.can_push && ' ' + pushImpact(view, views)}
          </p>
        </div>
        <div className="flex flex-wrap gap-2">
          {repo.access.can_manage_members && (
            <Button onClick={() => setPreview(!preview)} size="sm" type="button" variant="secondary">
              <Eye />{preview ? 'Exit preview' : 'Preview'}
            </Button>
          )}
          {manage && (
            <Button asChild size="sm" variant="success">
              <Link params={params} search={{ section: 'invite' }} to="/$owner/$repo/settings"><UserPlus />Invite member</Link>
            </Button>
          )}
          {!manage && content.value && (
            <RepoCloneDropdown cloneRemoteUrl={content.value.clone_remote_url} repo={repo} view={view} viewName={name} />
          )}
        </div>
      </header>
      <div className="mt-8">
        {files ? (
          <RepositoryViewMap files={files} key={view} manage={manage} params={params} repo={repo} view={view} />
        ) : content.status === 'loading' && <PendingSurface label="Loading visible files" onRetry={content.retry}><ReadmeSkeleton /></PendingSurface>}
      </div>
      <div className="flex flex-wrap items-center justify-between gap-3 border-y border-border py-3 text-sm">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-2">
          {files && <span className="tabular-nums">{files.length.toLocaleString()} {files.length === 1 ? 'file' : 'files'}</span>}
          {manage ? <RepositoryViewDependencies params={params} repo={repo} view={view} /> : (
            <button className="inline-flex items-center gap-1 font-medium hover:underline" onClick={() => search.open('asks')} type="button">
              Find an open ask <ArrowRight className="size-3.5" />
            </button>
          )}
        </div>
        <div className="flex flex-wrap items-center gap-2">
          {manage && (content.value ? (
            <RepoCloneDropdown cloneRemoteUrl={content.value.clone_remote_url} repo={repo} view={view} viewName={name} />
          ) : content.status === 'loading' && <CloneButton disabled />)}
          <Button asChild size="sm" variant="secondary">
            <Link params={params} search={{}} to="/$owner/$repo/code"><Code />Browse code</Link>
          </Button>
        </div>
      </div>
      <section aria-label="Latest updates" className="my-8">
        <div className="mb-2 flex items-center justify-between gap-3">
          <h2 className="text-lg font-semibold tracking-tight">Latest updates</h2>
          <button className="inline-flex items-center gap-1 text-sm hover:underline" onClick={() => search.open('updates')} type="button">
            Pushes &amp; merges <ArrowRight className="size-3.5" />
          </button>
        </div>
        <HistoryFeedState empty="No changes visible in this view." resource={updates.resource}>
          {({ entries }) => entries.slice(0, 3).map((entry) => (
            <Link
              className="flex items-center gap-3 border-t border-border py-3 text-sm hover:bg-muted/60"
              key={entry.id}
              params={{ ...params, entryId: entry.source_id }}
              search={{}}
              to="/$owner/$repo/updates/$entryId"
            >
              <GitCommitHorizontal className="size-4 shrink-0 text-muted-foreground" />
              <div className="min-w-0 flex-1">
                <p className="truncate font-medium">{historyCommitTitle(entry)}</p>
                <p className="mt-0.5 text-xs text-muted-foreground">
                  {[historyEntryKindLabel(entry.kind), historyEntryCountLabel(entry, view, views)].filter(Boolean).join(' · ')}
                </p>
              </div>
              {entry.occurred_at_unix !== null && <RelativeTimestamp className="text-xs text-muted-foreground" value={entry.occurred_at_unix} />}
            </Link>
          ))}
        </HistoryFeedState>
      </section>
      <section aria-label="Repository README">
        <h2 className="mb-2 text-lg font-semibold tracking-tight">About {repo.name}</h2>
        {hasRepositoryAbout(repo) && <RepositoryAbout repo={repo} />}
        <div className="mt-4"><RepositoryLanguageBar languages={languages} /></div>
        <RepositoryReadme content={content} file={file} params={params} selectedPath={selectedPath} />
      </section>
    </PageContent>
  )
}

function RepositoryReadme({
  content,
  file,
  params,
  selectedPath,
}: {
  content: CachedResource<RepoContent>
  file: CachedResource<RepoFile>
  params: RepoParams
  selectedPath: string | null
}) {
  const files = content.value?.files
  if (files?.length === 0) return null
  if (files && !selectedPath) {
    return (
      <PanelState>
        <FileQuestion className="size-5" />
        <span>No README is visible in this view.</span>
      </PanelState>
    )
  }
  const error = content.error ?? file.error
  if (error && !file.value) {
    return (
      <PanelState role="alert" tone="error">
        <TriangleAlert className="size-5" />
        <span>{error}</span>
        <Button onClick={content.error ? content.retry : file.retry} size="sm" type="button" variant="secondary">
          Retry
        </Button>
      </PanelState>
    )
  }
  if (!file.value) {
    return (
      <PendingSurface className="min-h-[220px]" label="Loading repository README" onRetry={file.retry}>
        <ReadmeSkeleton />
      </PendingSurface>
    )
  }
  return (
    <Entrance key={file.value.oid}>
      <RepositoryFileContent file={file.value} htmlMode="preview" params={params} version={MAIN} />
    </Entrance>
  )
}
