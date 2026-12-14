import type { ReadableRepoSummary, RepoContent, RepoParams } from '@/api/types'
import { PanelState } from '@/components/empty-state'
import { PageContent, PageRail } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { ViewingAsStatus } from './viewing-as-picker'
import { Button } from '@/components/ui/button'
import type { CachedResource } from '@/lib/use-cached-resource'
import { ExternalLink, FileQuestion, History, TriangleAlert } from 'lucide-react'
import { CloneButton, RepoCloneDropdown } from './repo-clone-dropdown'
import { useRepoLayout, useRepoViews } from './repo-layout-context'
import { ReadmeSkeleton } from './repository-code-skeletons'
import { RepositoryFileContent } from './repository-file-content'
import type { RepoFile } from './repo-file-highlight'
import { RepoViewingAsPicker, useViewingAs } from './use-viewing-as'
import { Entrance } from '@/components/entrance'

const MAIN = { kind: 'main' } as const

export function RepoHomePage({
  content,
  file,
  params,
  repo,
  selectedPath,
}: {
  content: CachedResource<RepoContent>
  file: CachedResource<RepoFile>
  params: RepoParams
  repo: ReadableRepoSummary
  selectedPath: string | null
}) {
  const { options, view } = useViewingAs()
  const views = useRepoViews()
  const search = useRepositorySearch()
  const name = views.name(view)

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
  return (
    <PageRail>
      <div className="flex h-16 items-center gap-1 sm:gap-2">
        <h1 className="sr-only">{repo.name}</h1>
        <div className="mr-auto flex min-w-0 items-center [&>button]:min-w-0 [&>button]:shrink max-sm:[&>button>svg:first-child]:hidden">
          {options.length > 1 ? <RepoViewingAsPicker /> : <ViewingAsStatus name={name} />}
        </div>
        {repo.website_url && (
          <Button asChild className="text-muted-foreground max-sm:w-8" size="sm" variant="ghost">
            <a aria-label="Website" href={repo.website_url} rel="noopener noreferrer" target="_blank" title={repo.website_url}>
              <ExternalLink /><span className="max-sm:sr-only">Website</span>
            </a>
          </Button>
        )}
        <Button aria-label="Updates" className="text-muted-foreground max-sm:w-8" onClick={() => search.open('updates')} size="sm" title="Updates" type="button" variant="ghost">
          <History /><span className="max-sm:sr-only">Updates</span>
        </Button>
        {content.value ? (
          <RepoCloneDropdown cloneRemoteUrl={content.value.clone_remote_url} repo={repo} view={view} viewName={name} />
        ) : content.status === 'loading' && <CloneButton disabled />}
      </div>
      <section aria-label="Repository README" className="min-w-0 [--preview-height:max(20rem,calc(100dvh-var(--app-topbar)-4rem))]">
        <RepositoryReadme content={content} file={file} params={params} selectedPath={selectedPath} />
      </section>
    </PageRail>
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
  const { repo } = useRepoLayout()
  const files = content.value?.files
  if (files && !selectedPath && !content.error) {
    return (
      <PanelState>
        {repo.description && <p className="text-sm text-foreground">{repo.description}</p>}
        <FileQuestion className="size-5" />
        <span>{files.length ? 'No README is visible in this view.' : 'No files are visible in this view.'}</span>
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
