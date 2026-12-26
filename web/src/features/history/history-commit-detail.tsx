import { EmptyState, PanelState } from '@/components/empty-state'
import { Entrance } from '@/components/entrance'
import { FileSystemTree } from '@/components/file-system-tree'
import { VisibilityBadge } from '@/components/visibility-badge'
import { useStableCallback } from '@/lib/use-stable-callback'
import type { CommitFileResponse } from '@/api/types.generated'
import type { CommitDetailState } from '@/features/history/history-state'
import { GitCommit, TriangleAlert } from 'lucide-react'
import type { ReactNode } from 'react'
import { ChangedFilesWorkbench, useChangedFileNavigation, type ChangedFilesProps } from './changed-files-workbench'

type CommitDetailPanelProps = Omit<ChangedFilesProps, 'onCloseDiff'> & {
  commitContext?: ReactNode
  commitState: CommitDetailState
}

function commitFileMeta(file: CommitFileResponse) {
  return (
    <>
      <abbr className="no-underline" title={file.kind}>{file.kind[0]}</abbr>
      <VisibilityBadge compact visibility={file.label} />
    </>
  )
}

export function CommitDetailPanel(props: CommitDetailPanelProps) {
  const { commitContext, commitState, onSelectFile, selectedFilePath } = props
  const navigation = useChangedFileNavigation()
  const selectFile = useStableCallback((file: CommitFileResponse) => {
    onSelectFile(file.path)
    navigation.setOpen(false)
  })
  if (commitState.status === 'failed') {
    return (
      <PanelState tone="error">
        <TriangleAlert className="size-5" />
        <span>{commitState.error}</span>
      </PanelState>
    )
  }

  if (!commitState.commit) {
    return (
      <PanelState>
        <GitCommit className="size-5" />
        <span>Select a commit</span>
      </PanelState>
    )
  }

  const commit = commitState.commit
  const selected = commit.files.find((file) => file.path === selectedFilePath)
  const showTree = commit.files.length > 1 || !selected
  return (
    <Entrance className="min-w-0">
      <div className="px-(--app-inset)">{commitContext}</div>
      {commit.files.length === 0 ? (
        <EmptyState
          inline
          className="py-8"
          title={commit.files_truncated ? 'Changed files are outside the bounded file list.' : 'No file changes in this comparison.'}
        />
      ) : (
        <div className="mt-4 px-(--app-inset)">
          <ChangedFilesWorkbench
            {...props}
            mobileLabel={`Changed files (${commit.files.length})`}
            navigation={navigation}
            navigationLabel="Commit file navigator"
            navigator={showTree ? (
              <div className="max-h-[min(40dvh,24rem)] overflow-auto lg:max-h-[min(70vh,720px)]">
                <FileSystemTree
                  key={commit.projected_id}
                  expandFolders
                  files={commit.files}
                  renderFileMeta={commitFileMeta}
                  showVisibility={false}
                  onSelectFile={selectFile}
                  selectedFilePath={selectedFilePath}
                />
              </div>
            ) : null}
            diffActions={selected && (
              <div className="flex items-center gap-2 text-xs text-muted-foreground">
                <span>{selected.kind}</span>
                <VisibilityBadge compact visibility={selected.label} />
              </div>
            )}
            selectedFileLines={selected?.lines}
          />
        </div>
      )}
    </Entrance>
  )
}
