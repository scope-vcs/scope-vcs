import type { ReadableRepoSummary, RepoContent, RepoParams } from '@/api/types'
import { PanelState } from '@/components/empty-state'
import { PageContent, PageRail } from '@/components/page-header'
import { PendingSurface } from '@/components/pending-surface'
import { CopyableCodeBlock } from '@/components/copyable-code-block'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import { viewingAsSearch } from './viewing-as'
import { ViewingAsStatus } from './viewing-as-picker'
import { Button } from '@/components/ui/button'
import type { CachedResource } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { Code, ExternalLink, FileQuestion, History, TriangleAlert } from 'lucide-react'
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
  const { options, view, reader } = useViewingAs()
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
    <PageRail className="max-[360px]:px-1.5">
      <div className="flex min-h-14 items-center justify-between gap-2 py-2 max-sm:[&_button]:gap-1 max-sm:[&_button]:px-2 max-sm:[&>button]:min-w-0 max-sm:[&>button]:shrink max-[375px]:[&>button>svg:first-child]:hidden">
        <h1 className="sr-only">{repo.name}</h1>
        {options.length > 1 ? <RepoViewingAsPicker /> : <ViewingAsStatus name={name} />}
        <div className="ml-auto flex shrink-0 items-center gap-1 sm:gap-1.5">
          {repo.website_url && (
            <Button asChild size="sm" variant="ghost">
              <a aria-label="Website" className="max-sm:px-2" href={repo.website_url} rel="noopener noreferrer" target="_blank" title={repo.website_url}>
                <ExternalLink /><span className="max-sm:sr-only">Website</span>
              </a>
            </Button>
          )}
          <Button aria-label="Updates" onClick={() => search.open('updates')} size="sm" title="Updates" type="button" variant="ghost">
            <History /><span className="max-sm:sr-only">Updates</span>
          </Button>
          {content.value ? (
            <RepoCloneDropdown cloneRemoteUrl={content.value.clone_remote_url} repo={repo} view={view} viewName={name} />
          ) : content.status === 'loading' && <CloneButton disabled />}
          <Button asChild size="sm">
            <Link aria-label="Browse code" className="max-sm:px-2" params={params} search={viewingAsSearch(view, reader)} to="/$owner/$repo/code">
              <Code className="max-sm:hidden" />Code
            </Link>
          </Button>
        </div>
      </div>
      <section aria-label="Repository README" className="min-w-0 [&_iframe]:min-h-[48rem] [&_iframe]:rounded-md">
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
