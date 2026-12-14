import type { RepoContent, RepoParams } from '@/api/types'
import { PanelState } from '@/components/empty-state'
import { FileWorkbench } from '@/components/file-workbench'
import { PendingSurface } from '@/components/pending-surface'
import { isRepositoryHtmlPath } from '@/components/repository-html'
import type { RepositoryHtmlMode } from '@/components/repository-html-renderer'
import { Popover } from '@/components/ui/popover'
import { useWorkspaceTabs } from '@/components/use-workspace-tabs'
import { VisibilityBadge } from '@/components/visibility-badge'
import { WorkspaceTabStrip } from '@/components/workspace-tab-strip'
import {
  workspaceTabDomIds,
  workspaceTabPanelId,
  pruneWorkspaceTabs,
  type WorkspaceTabItem,
} from '@/components/workspace-tab-model'
import { formatBytes } from '@/lib/format-bytes'
import type { CachedResource } from '@/lib/use-cached-resource'
import { displayRouteFilePath, routeFileName, selectedRouteFilePath } from '@/lib/route-file'
import { FileQuestion, Info, TriangleAlert, Code, Eye } from 'lucide-react'
import { useLayoutEffect, useRef, useState, type ReactNode } from 'react'
import {
  readRepositorySourceScroll,
  writeRepositorySourceScroll,
} from './repository-source-scroll-cache'
import {
  FileNavigatorSkeleton,
  SourceCodeSkeleton,
  SourceTabStripSkeleton,
} from './repository-code-skeletons'
import { RepositoryFileContent } from './repository-file-content'
import type { RepoFile } from './repo-file-highlight'
import type { RepositoryVersion } from './repository-version'
import { useViewingAs } from './use-viewing-as'
import { Entrance } from '@/components/entrance'
import { ToggleGroup, ToggleGroupItem } from '../../components/ui/toggle-group'
import {
  Tooltip,
  TooltipContent,
  TooltipProvider,
  TooltipTrigger,
} from '../../components/ui/tooltip'
import { FileSystemTree } from '@/components/file-system-tree'
import type { RepoFileResponse } from '@/api/types.generated'

const CODE_TAB_SET_ID = 'repository-code-files'

export function RepositoryCodeView({
  content,
  file,
  onSelectFilePath,
  params,
  selectedPath,
  sourceDrawer,
  sourceTools,
  version,
  workspaceTabs,
}: {
  content: CachedResource<RepoContent>
  file: CachedResource<RepoFile>
  onSelectFilePath: (path: string) => void
  params: RepoParams
  selectedPath: string | null
  sourceDrawer?: ReactNode
  sourceTools?: ReactNode
  version: RepositoryVersion
  workspaceTabs: ReturnType<typeof useWorkspaceTabs>
}) {
  const [navigationOpen, setNavigationOpen] = useState(false)
  const { hasMixedVisibility } = useViewingAs()
  const fileNavigatorRef = useRef<HTMLDivElement>(null)
  const tree = content.value
  const openPath = workspaceTabs.state.openIds.includes(selectedPath ?? '')
    ? selectedPath
    : null
  const visiblePaths = tree
    ? tree.files.map((file) => displayRouteFilePath(file.path))
    : workspaceTabs.state.openIds
  const availablePaths = selectedPath && !visiblePaths.includes(selectedPath)
    ? [...visiblePaths, selectedPath]
    : visiblePaths

  function selectFile(path: string, pinned: boolean) {
    workspaceTabs.open(displayRouteFilePath(path), pinned)
    onSelectFilePath(path)
    setNavigationOpen(false)
  }

  return (
    <section>
      <FileWorkbench
        className="border-t border-border lg:min-h-[calc(100dvh-var(--app-chrome))]"
        navigationOpen={navigationOpen}
        onNavigationOpenChange={setNavigationOpen}
        selectedPath={openPath}
      >
        <div
          aria-label="Repository file navigator"
          className="min-w-0 py-3 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          ref={fileNavigatorRef}
          tabIndex={-1}
        >
          {tree ? (
            <Entrance>
              <RepositoryFileNavigator
                files={tree.files}
                onSelectFile={selectFile}
                selectedPath={selectedRouteFilePath(
                  tree.files,
                  openPath ?? undefined,
                )}
                showVisibility={hasMixedVisibility}
              />
            </Entrance>
          ) : content.error ? (
            <FileNavigatorError error={content.error} retry={content.retry} />
          ) : (
            <PendingSurface
              className="min-h-[220px]"
              label="Loading repository files"
              onRetry={content.retry}
            >
              <FileNavigatorSkeleton showVisibility={hasMixedVisibility} />
            </PendingSurface>
          )}
        </div>
        <SourcePane
          availablePaths={availablePaths}
          emptyMessage={tree && !selectedPath
            ? tree.files.length
              ? 'No README in this version. Browse the files or use search to get started.'
              : 'Run scope push --main from the CLI to add files to this repository.'
            : 'Select a file to inspect its contents.'}
          error={file.error}
          file={file.value}
          loading={file.status === 'loading' || (!tree && !content.error && !selectedPath)}
          onActivateTab={onSelectFilePath}
          onEmptyTabFocus={() => {
            setNavigationOpen(true)
            requestAnimationFrame(() => fileNavigatorRef.current?.focus())
          }}
          onPinTab={(path) => workspaceTabs.open(path, true)}
          params={params}
          retry={selectedPath ? file.retry : content.retry}
          scrollKey={file.identity}
          selectedPath={openPath}
          showVisibility={hasMixedVisibility}
          sourceDrawer={sourceDrawer}
          sourceTools={sourceTools}
          version={version}
          workspaceTabs={workspaceTabs}
        />
      </FileWorkbench>
    </section>
  )
}

function FileNavigatorError({
  error,
  retry,
}: {
  error: string
  retry: () => void
}) {
  return (
    <PanelState onRetry={retry} role="alert" tone="error">
      <TriangleAlert className="size-5" />
      <span>{error}</span>
    </PanelState>
  )
}

function SourcePane({
  availablePaths,
  emptyMessage,
  error,
  file,
  loading,
  onActivateTab,
  onEmptyTabFocus,
  onPinTab,
  params,
  retry,
  scrollKey,
  selectedPath,
  showVisibility,
  sourceDrawer,
  sourceTools,
  version,
  workspaceTabs,
}: {
  availablePaths: string[]
  emptyMessage: string
  error: string | null
  file: RepoFile | null
  loading: boolean
  onActivateTab: (path: string) => void
  onEmptyTabFocus: () => void
  onPinTab: (path: string) => void
  params: RepoParams
  retry: () => void
  scrollKey: string | null
  selectedPath: string | null
  showVisibility: boolean
  sourceDrawer: ReactNode
  sourceTools: ReactNode
  version: RepositoryVersion
  workspaceTabs: ReturnType<typeof useWorkspaceTabs>
}) {
  const activeTabDomIds = selectedPath
    ? workspaceTabDomIds(CODE_TAB_SET_ID, selectedPath)
    : null
  const contentRef = useRef<HTMLDivElement>(null)
  const fileIdentity = selectedPath && file ? `${file.path}:${file.oid}` : selectedPath
  const [display, setDisplay] = useState<{ identity: string | null; mode: RepositoryHtmlMode }>({
    identity: fileIdentity,
    mode: 'preview',
  })
  if (display.identity !== fileIdentity) {
    setDisplay({ identity: fileIdentity, mode: 'preview' })
  }
  const htmlMode = display.identity === fileIdentity ? display.mode : 'preview'
  const meta = file && selectedPath && !loading && !error ? (
    <>
      {sourceTools}
      {file.content.kind === 'text' && isRepositoryHtmlPath(file.path) && (
        <RepositoryHtmlModeToggle
          mode={htmlMode}
          onSelect={(mode) => setDisplay({ identity: fileIdentity, mode })}
          path={file.path}
        />
      )}
      <FileMeta file={file} showVisibility={showVisibility} />
    </>
  ) : undefined

  useLayoutEffect(() => {
    if (contentRef.current) {
      contentRef.current.scrollTop = readRepositorySourceScroll(scrollKey)
    }
  }, [scrollKey])

  return (
    <div className="min-w-0">
      {loading && !selectedPath ? <SourceTabStripSkeleton /> : (
        <RepositoryTabStrip
          availablePaths={availablePaths}
          meta={meta}
          onActivateTab={onActivateTab}
          onEmptyTabFocus={onEmptyTabFocus}
          onPinTab={onPinTab}
          selectedPath={selectedPath}
          workspaceTabs={workspaceTabs}
        />
      )}
      {selectedPath && sourceDrawer}
      <div
        aria-label={activeTabDomIds ? undefined : 'Repository file viewer'}
        aria-labelledby={activeTabDomIds?.tabId}
        className="max-h-[calc(100dvh-var(--app-chrome)-84px)] overflow-auto outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
        id={workspaceTabPanelId(CODE_TAB_SET_ID)}
        onScroll={(event) =>
          writeRepositorySourceScroll(scrollKey, event.currentTarget.scrollTop)
        }
        ref={contentRef}
        role={selectedPath ? 'tabpanel' : undefined}
        tabIndex={selectedPath ? 0 : undefined}
      >
        <SourceContent
          htmlMode={htmlMode}
          emptyMessage={emptyMessage}
          error={error}
          file={file}
          loading={loading}
          params={params}
          retry={retry}
          selectedPath={selectedPath}
          version={version}
        />
      </div>
    </div>
  )
}

function RepositoryTabStrip({
  availablePaths,
  meta,
  onActivateTab,
  onEmptyTabFocus,
  onPinTab,
  selectedPath,
  workspaceTabs,
}: {
  availablePaths: string[]
  meta: ReactNode
  onActivateTab: (path: string) => void
  onEmptyTabFocus: () => void
  onPinTab: (path: string) => void
  selectedPath: string | null
  workspaceTabs: ReturnType<typeof useWorkspaceTabs>
}) {
  const items = availablePaths.map(workspaceTabItem)
  const itemById = new Map(items.map((item) => [item.id, item]))
  const availableIds = new Set(itemById.keys())
  const openState = pruneWorkspaceTabs(workspaceTabs.state, availableIds)
  const tabs = openState.openIds.flatMap((id) => {
    const item = itemById.get(id)
    return item ? [item] : []
  })

  function closeTab(id: string) {
    const result = workspaceTabs.close(id, availableIds)
    if (id === selectedPath && result.activeId) onActivateTab(result.activeId)
    return result.focusId
  }

  return (
    <div className="flex flex-wrap items-center">
      <div className="min-w-0 flex-[1_1_10rem]">
        <WorkspaceTabStrip
          activeId={selectedPath}
          ariaLabel="Open repository files"
          onActivate={onActivateTab}
          onClose={closeTab}
          onEmptyFocus={onEmptyTabFocus}
          onPin={onPinTab}
          previewId={openState.previewId}
          tabSetId={CODE_TAB_SET_ID}
          tabs={tabs}
        />
      </div>
      {meta && (
        <div className="ml-auto flex min-h-10 items-center gap-2 pr-3 text-xs text-muted-foreground">
          {meta}
        </div>
      )}
    </div>
  )
}

function SourceContent({
  htmlMode,
  emptyMessage,
  error,
  file,
  loading,
  params,
  retry,
  selectedPath,
  version,
}: {
  emptyMessage: string
  error: string | null
  file: RepoFile | null
  loading: boolean
  params: RepoParams
  retry: () => void
  selectedPath: string | null
  htmlMode: RepositoryHtmlMode
  version: RepositoryVersion
}) {
  if (loading) {
    return (
      <PendingSurface
        className="min-h-[220px]"
        label={selectedPath ? `Loading ${displayRouteFilePath(selectedPath)}` : 'Loading repository introduction'}
        key={selectedPath ?? 'introduction'}
        onRetry={retry}
      >
        <SourceCodeSkeleton />
      </PendingSurface>
    )
  }

  if (!selectedPath) {
    return (
      <PanelState>
        <FileQuestion className="size-5" />
        <span>{emptyMessage}</span>
      </PanelState>
    )
  }

  if (error) {
    return (
      <PanelState onRetry={retry} role="alert" tone="error">
        <TriangleAlert className="size-5" />
        <span>{error}</span>
      </PanelState>
    )
  }

  if (!file) {
    return (
      <PanelState>
        <FileQuestion className="size-5" />
        <span>This file is no longer available in the current scoped view.</span>
      </PanelState>
    )
  }

  return (
    <Entrance className="min-h-full" key={file.oid}>
      <RepositoryFileContent file={file} htmlMode={htmlMode} params={params} version={version} />
    </Entrance>
  )
}

function FileMeta({
  file,
  showVisibility,
}: {
  file: RepoFile
  showVisibility: boolean
}) {
  return (
    <>
      <Popover
        className="w-[min(280px,calc(100vw-3rem))] text-xs"
        label="File details"
        renderPanel={() => (
          <>
            <p>{formatBytes(file.size_bytes)}</p>
            <p className="mt-1 break-all font-mono">Blob: {file.oid}</p>
            {isRepositoryHtmlPath(file.path) && (
              <p className="mt-2 text-muted-foreground">
                Sandboxed document. Repository HTML runs in an isolated preview.
              </p>
            )}
          </>
        )}
        renderTrigger={(props) => (
          <button
            aria-label="File details"
            className="flex cursor-pointer items-center rounded p-1 hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
            type="button"
            {...props}
          >
            <Info aria-hidden="true" className="size-3.5" />
          </button>
        )}
      />
      {showVisibility && <VisibilityBadge compact visibility={file.label} />}
    </>
  )
}

function workspaceTabItem(path: string): WorkspaceTabItem {
  return {
    id: path,
    label: routeFileName(path),
    title: displayRouteFilePath(path),
  }
}

const modeItemClassName =
  'h-6 w-[26px] rounded-sm p-0 aria-checked:bg-foreground/20 aria-checked:text-foreground aria-checked:hover:bg-foreground/20 dark:aria-checked:hover:bg-foreground/20'

function RepositoryHtmlModeToggle({
  mode,
  onSelect,
  path,
}: {
  mode: RepositoryHtmlMode
  onSelect: (mode: RepositoryHtmlMode) => void
  path: string
}) {
  return (
    <TooltipProvider>
      <ToggleGroup
        aria-label={`${displayRouteFilePath(path)} display mode`}
        className="rounded-md p-0.5"
        onValueChange={(value) => {
          if (value === 'preview' || value === 'source') onSelect(value)
        }}
        type="single"
        value={mode}
      >
        <Tooltip>
          <TooltipTrigger asChild>
            <ToggleGroupItem aria-label="Preview" className={modeItemClassName} value="preview">
              <Eye aria-hidden="true" className="size-3.5" />
            </ToggleGroupItem>
          </TooltipTrigger>
          <TooltipContent>Preview</TooltipContent>
        </Tooltip>
        <Tooltip>
          <TooltipTrigger asChild>
            <ToggleGroupItem aria-label="Source" className={modeItemClassName} value="source">
              <Code aria-hidden="true" className="size-3.5" />
            </ToggleGroupItem>
          </TooltipTrigger>
          <TooltipContent>Source</TooltipContent>
        </Tooltip>
      </ToggleGroup>
    </TooltipProvider>
  )
}

function RepositoryFileNavigator({
  files,
  onSelectFile,
  selectedPath,
  showVisibility,
}: {
  files: RepoFileResponse[]
  onSelectFile: (path: string, pinned: boolean) => void
  selectedPath: string | null
  showVisibility: boolean
}) {
  if (files.length === 0) {
    return <p className="px-2 py-4 text-xs text-muted-foreground">No files yet.</p>
  }

  return (
    <>
      <div className="mb-2 flex items-baseline justify-between gap-2 px-2 text-xs">
        <h2 className="font-medium">Files</h2>
        <span className="text-muted-foreground">{files.length}</span>
      </div>
      <FileSystemTree
        files={files}
        onActivateFile={(file) => onSelectFile(file.path, true)}
        onSelectFile={(file) => onSelectFile(file.path, false)}
        selectedFilePath={selectedPath}
        showVisibility={showVisibility}
      />
    </>
  )
}
