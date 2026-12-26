import type { ReadableRepoSummary, RepoContent, RepoParams } from '@/api/types'
import { WorkbenchPane } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useWorkspaceTabs } from '@/components/use-workspace-tabs'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import type { CachedResource } from '@/lib/use-cached-resource'
import { ChevronDown, GitBranch, GitPullRequest, History } from 'lucide-react'
import { CloneButton, RepoCloneDropdown } from './repo-clone-dropdown'
import type { RepoFile } from './repo-file-highlight'
import { useRepoScope, useRepoViews } from './repo-layout-context'
import { repoResourceKey } from './repo-resource'
import { RepositoryCodeView } from './repository-code-view'
import {
  RepositoryFileDependenciesPanel,
  RepositoryFileDependenciesToggle,
  useRepositoryFileDependencies,
} from './repository-file-dependencies-panel'
import { RepositoryLanguageBar } from './repository-language-bar'
import { useRepoLanguages } from './use-repo-languages'
import { RepositoryLatestActivity } from './repository-latest-activity'
import { RepositoryRequestStrip, RepositoryUpdateStrip } from './repository-version-strip'
import { repositoryVersionKey, type RepositoryVersion } from './repository-version'
import { RepoViewingAsPicker, useViewingAs } from './use-viewing-as'
import { ViewingAsStatus } from './viewing-as-picker'

export function RepoCodePage({
  content,
  file,
  onSelectFilePath,
  params,
  repo,
  selectedPath,
  version,
}: {
  content: CachedResource<RepoContent>
  file: CachedResource<RepoFile>
  onSelectFilePath: (path: string) => void
  params: RepoParams
  repo: ReadableRepoSummary
  selectedPath: string | null
  version: RepositoryVersion
}) {
  const workspaceTabs = useWorkspaceTabs({ activeId: selectedPath })
  const { options, view } = useViewingAs()
  const views = useRepoViews()
  const scope = useRepoScope(repo)
  const dependencies = useRepositoryFileDependencies({ params, repo, selectedPath, version })

  return (
    <WorkbenchPane className="flex h-[calc(100dvh-var(--app-topbar))] min-h-[30rem] flex-col px-(--app-inset)">
      <h1 className="sr-only">Code</h1>
      <div className="flex min-h-16 flex-wrap items-center gap-x-2 gap-y-2 py-3 sm:gap-x-4">
        <VersionButton version={version} />
        <div className="order-last flex min-w-0 basis-full items-center gap-3 empty:hidden md:order-none md:flex-1">
          {version.kind === 'main' && <MainActivity params={params} repo={repo} />}
          {version.kind === 'request' && <RepositoryRequestStrip params={params} repo={repo} requestId={version.id} />}
          {version.kind === 'update' && <RepositoryUpdateStrip entryId={version.id} params={params} repo={repo} selectedPath={selectedPath} />}
        </div>
        <div className="ml-auto flex min-w-0 flex-1 items-center justify-end gap-2 md:max-w-fit [&>button]:min-w-0 [&>button]:shrink max-sm:[&>button>svg:first-child]:hidden">
          {options.length > 1 ? <RepoViewingAsPicker /> : <ViewingAsStatus name={views.name(view)} />}
          {repo.lifecycle_state === 'Ready' && (content.value ? (
            <RepoCloneDropdown
              cloneRemoteUrl={content.value.clone_remote_url}
              repo={repo}
              view={view}
              viewName={views.name(view)}
            />
          ) : content.status === 'loading' && <CloneButton disabled />)}
        </div>
      </div>
      <RepositoryCodeView
        content={content}
        file={file}
        onSelectFilePath={onSelectFilePath}
        params={params}
        place={scope && repoResourceKey(scope, view, repositoryVersionKey(version))}
        selectedPath={selectedPath}
        sourceDrawer={dependencies && (
          <RepositoryFileDependenciesPanel dependencies={dependencies} onSelectFilePath={onSelectFilePath} />
        )}
        sourceTools={dependencies && <RepositoryFileDependenciesToggle dependencies={dependencies} />}
        version={version}
        workspaceTabs={workspaceTabs}
      />
    </WorkbenchPane>
  )
}

function MainActivity({ params, repo }: { params: RepoParams; repo: ReadableRepoSummary }) {
  const languages = useRepoLanguages({ params, repo })
  return (
    <>
      <RepositoryLatestActivity params={params} repo={repo} />
      {languages.status === 'loading'
        ? <span aria-hidden className="h-1.5 w-16 shrink-0 sm:w-24" />
        : <RepositoryLanguageBar languages={languages.value} />}
    </>
  )
}

function VersionButton({ version }: { version: RepositoryVersion }) {
  const search = useRepositorySearch()
  const Icon = version.kind === 'main' ? GitBranch : version.kind === 'request' ? GitPullRequest : History
  return (
    <Button
      aria-label="Change version"
      className="min-w-0 max-sm:gap-1 max-sm:px-2"
      onClick={() => search.open('versions')}
      size="sm"
      type="button"
      variant="secondary"
    >
      <Icon className="max-sm:hidden" />
      <span className="truncate">
        {version.kind === 'main' ? 'main' : version.kind === 'request' ? 'Request' : 'Past update'}
      </span>
      <ChevronDown />
    </Button>
  )
}
