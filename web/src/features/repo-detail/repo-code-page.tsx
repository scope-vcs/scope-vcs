import type { ReadableRepoSummary, RepoContent, RepoParams } from '@/api/types'
import { WorkbenchBar, WorkbenchPane } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { useWorkspaceTabs } from '@/components/use-workspace-tabs'
import { useRepositorySearch } from '@/features/repo-search/repository-search-context'
import type { CachedResource } from '@/lib/use-cached-resource'
import { Link } from '@tanstack/react-router'
import { ArrowLeft, ChevronDown, GitBranch, GitPullRequest, History } from 'lucide-react'
import { CloneButton, RepoCloneDropdown } from './repo-clone-dropdown'
import type { RepoFile } from './repo-file-highlight'
import { useRepoViews } from './repo-layout-context'
import { RepositoryCodeView } from './repository-code-view'
import {
  RepositoryFileDependenciesPanel,
  RepositoryFileDependenciesToggle,
  useRepositoryFileDependencies,
} from './repository-file-dependencies-panel'
import { RepositoryLanguageBar } from './repository-language-bar'
import { useRepoLanguages } from './use-repo-languages'
import { viewingAsSearch } from './viewing-as'
import { RepositoryLatestActivity } from './repository-latest-activity'
import { RepositoryRequestStrip, RepositoryUpdateStrip } from './repository-version-strip'
import type { RepositoryVersion } from './repository-version'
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
  const { options, view, reader } = useViewingAs()
  const views = useRepoViews()
  const dependencies = useRepositoryFileDependencies({ params, repo, selectedPath, version })

  return (
    <WorkbenchPane>
      <WorkbenchBar
        className="max-sm:gap-x-2"
        actions={(
          <>
            {options.length > 1 ? <RepoViewingAsPicker /> : <ViewingAsStatus name={views.name(view)} />}
            {repo.lifecycle_state === 'Ready' && (content.value ? (
              <RepoCloneDropdown
                cloneRemoteUrl={content.value.clone_remote_url}
                repo={repo}
                view={view}
                viewName={views.name(view)}
              />
            ) : content.status === 'loading' && <CloneButton disabled />)}
          </>
        )}
        summary={(
          <div className="flex min-w-0 items-center gap-2 sm:gap-3">
            <Link
              className="flex shrink-0 items-center gap-1 rounded text-[13px] hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring max-sm:size-8 max-sm:justify-center"
              params={params}
              search={viewingAsSearch(view, reader)}
              title="Home"
              to="/$owner/$repo"
            >
              <ArrowLeft aria-hidden="true" className="size-4 sm:size-3.5" />
              <span className="max-sm:sr-only">Home</span>
            </Link>
            <VersionButton version={version} />
          </div>
        )}
        title="Code"
      />
      {version.kind === 'main' && <MainActivity params={params} repo={repo} />}
      {version.kind === 'request' && <RepositoryRequestStrip params={params} repo={repo} requestId={version.id} />}
      {version.kind === 'update' && <RepositoryUpdateStrip entryId={version.id} params={params} repo={repo} selectedPath={selectedPath} />}
      <RepositoryCodeView
        content={content}
        file={file}
        onSelectFilePath={onSelectFilePath}
        params={params}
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
      <RepositoryLanguageBar languages={languages.value} />
    </>
  )
}

function VersionButton({ version }: { version: RepositoryVersion }) {
  const search = useRepositorySearch()
  const Icon = version.kind === 'main' ? GitBranch : version.kind === 'request' ? GitPullRequest : History
  return (
    <Button
      aria-label="Change version"
      className="min-w-0"
      onClick={() => search.open()}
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
