import { EmptyState, PanelState } from '@/components/empty-state'
import { FileWorkbench } from '@/components/file-workbench'
import { useRef, useState, type ReactElement, type ReactNode } from 'react'
import { ReviewFileDiffDrawer, type ReviewDiffAnnotations } from '../review/review-file-diff-drawer'
import type { CommitFileDiffState } from './history-state'
import type { FileLineChangesResponse } from '@/api/types.generated'

export type ChangedFilesProps = {
  diffAnnotations?: ReviewDiffAnnotations
  diffIdentity: string | null
  diffScrollTop: number
  fileDiffState: CommitFileDiffState
  onCloseDiff: () => void
  onDiffScroll: (scrollTop: number) => void
  onRetryDiff?: () => void
  onSelectFile: (path: string) => void
  selectedFilePath: string | null
}

export function useChangedFileNavigation(onCloseDiff: () => void, initiallyOpen = false) {
  const [open, setOpen] = useState(initiallyOpen)
  const ref = useRef<HTMLDivElement>(null)
  function closeDiff() {
    onCloseDiff()
    setOpen(true)
    requestAnimationFrame(() => ref.current?.focus())
  }
  return { open, setOpen, ref, closeDiff }
}

const DIFF_PANE_CLASS = 'h-[70vh] min-h-[340px] max-h-[720px] min-w-0 overflow-hidden'

export function ChangedFilesWorkbench({
  diffAnnotations, diffIdentity, diffScrollTop, fileDiffState, onDiffScroll, onRetryDiff,
  selectedFilePath, selectedFileLines = null, navigation, navigationLabel, navigator, toolbar,
  diffActions, diffContext, emptyFilesMessage, emptyPreviewMessage,
}: Omit<ChangedFilesProps, 'onCloseDiff' | 'onSelectFile'> & {
  selectedFileLines?: FileLineChangesResponse | null
  navigation: ReturnType<typeof useChangedFileNavigation>
  navigationLabel: string
  navigator: ReactElement | null
  toolbar?: ReactNode
  diffActions?: ReactNode
  diffContext?: ReactNode
  emptyFilesMessage?: string
  emptyPreviewMessage?: string
}) {
  const { closeDiff, open, setOpen, ref } = navigation
  const placeholder = <PanelState><span>{emptyPreviewMessage ?? 'Select a changed file'}</span></PanelState>
  const diff = selectedFilePath ? (
    <div className={DIFF_PANE_CLASS}>
      <ReviewFileDiffDrawer
        actions={diffActions}
        annotations={diffAnnotations}
        cacheKey={diffIdentity}
        context={diffContext}
        diff={fileDiffState.diff}
        error={fileDiffState.error}
        fullRender={fileDiffState.status === 'loaded' ? fileDiffState.fullRender : null}
        lines={selectedFileLines}
        loading={fileDiffState.status === 'loading'}
        onClose={closeDiff}
        onRetry={onRetryDiff}
        onScrollTopChange={onDiffScroll}
        scrollTop={diffScrollTop}
        selectedPath={selectedFilePath}
      />
    </div>
  ) : null
  if (navigator === null && emptyFilesMessage === undefined) return diff
  if (!diff && emptyFilesMessage === undefined) {
    return (
      <>
        {toolbar}
        <div aria-label={navigationLabel} className="px-(--app-inset)" ref={ref} tabIndex={-1}>
          {navigator}
        </div>
      </>
    )
  }
  const desktopPlaceholder = <div className={DIFF_PANE_CLASS}>{placeholder}</div>
  return (
    <>
      {toolbar}
      <FileWorkbench
        navigationOpen={open}
        onNavigationOpenChange={setOpen}
        selectedPath={selectedFilePath}
      >
        <div
          aria-label={navigationLabel}
          className="min-w-0 outline-none focus-visible:ring-2 focus-visible:ring-inset focus-visible:ring-ring"
          ref={ref}
          tabIndex={-1}
        >
          {navigator ?? <EmptyState inline className="py-8" title={emptyFilesMessage ?? ''} />}
        </div>
        {diff ?? <div className="hidden lg:contents">{desktopPlaceholder}</div>}
      </FileWorkbench>
    </>
  )
}
