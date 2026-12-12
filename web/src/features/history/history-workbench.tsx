import type { CommitSummary } from '@/api/types'
import { EmptyState } from '@/components/empty-state'
import { CommitDetailPanel } from '@/features/history/history-commit-detail'
import {
  readHistoryDiffScroll,
  writeHistoryDiffScroll,
} from '@/features/history/history-resource-cache'
import type { CommitDetailState, CommitFileDiffState } from '@/features/history/history-state'
import { History, GitCommit } from 'lucide-react'
import type { ReactNode } from 'react'
import type { ReviewDiffAnnotations } from '@/features/review/review-file-diff-drawer'
import { historyRowLabels } from '@/features/history/history-row-labels'
import { cn } from '@/lib/utils'

export function HistoryWorkbench({
  commitContext,
  commitState,
  commits,
  diffAnnotations,
  diffIdentity,
  emptyDescription,
  emptyTitle,
  fileDiffState,
  header,
  onCloseDiff,
  onRetryDiff,
  onSelectCommit,
  onSelectFile,
  selectedCommitId,
  selectedFilePath,
}: {
  commitContext?: ReactNode
  commitState: CommitDetailState
  commits: CommitSummary[]
  diffAnnotations?: ReviewDiffAnnotations
  diffIdentity: string | null
  emptyDescription: string
  emptyTitle: string
  fileDiffState: CommitFileDiffState
  header?: ReactNode
  onCloseDiff: () => void
  onRetryDiff?: () => void
  onSelectCommit: (commit: CommitSummary) => void
  onSelectFile: (path: string) => void
  selectedCommitId: string | null
  selectedFilePath: string | null
}) {
  return (
    <section>
      {header}
      {commits.length === 0 ? (
        <EmptyState
          description={emptyDescription}
          icon={<History />}
          title={emptyTitle}
        />
      ) : (
        <div>
          {commits.length > 1 ? (
            <div className="border-b border-border">
              <h2 className="px-(--app-inset) pt-3 pb-1 text-xs font-medium text-muted-foreground">
                {commits.length} commits in this revision
              </h2>
              <div className="max-h-72 overflow-y-auto">
                <CommitList
                  commits={commits}
                  onSelectCommit={onSelectCommit}
                  selectedCommitId={selectedCommitId}
                />
              </div>
            </div>
          ) : null}
          <CommitDetailPanel
            commitContext={commitContext}
            commitState={commitState}
            diffAnnotations={diffAnnotations}
            diffIdentity={diffIdentity}
            diffScrollTop={readHistoryDiffScroll(diffIdentity)}
            fileDiffState={fileDiffState}
            onCloseDiff={onCloseDiff}
            onDiffScroll={(scrollTop) => writeHistoryDiffScroll(diffIdentity, scrollTop)}
            onRetryDiff={onRetryDiff}
            onSelectFile={onSelectFile}
            selectedFilePath={selectedFilePath}
          />
        </div>
      )}
    </section>
  )
}

function CommitList({
  commits,
  onSelectCommit,
  selectedCommitId,
}: {
  commits: CommitSummary[]
  onSelectCommit: (commit: CommitSummary) => void
  selectedCommitId: string | null
}) {
  return (
    <div className="py-2">
      {commits.map((commit) => {
        const labels = historyRowLabels(commit)
        const selected = selectedCommitId === commit.projected_id
        return (
          <button
            aria-label={labels.ariaLabel}
            className={cn(
              'grid w-full grid-cols-[minmax(0,1fr)_auto] items-center gap-x-3 px-(--app-inset) py-2.5 text-left text-sm transition-colors',
              selected
                ? 'bg-accent shadow-[inset_2px_0_0_0_var(--foreground)]'
                : 'hover:bg-accent/50',
            )}
            key={commit.projected_id}
            onClick={() => onSelectCommit(commit)}
            title={commit.logical_commit_id}
            type="button"
          >
            <span className="flex min-w-0 items-center gap-2">
              <GitCommit className="size-3.5 shrink-0 text-muted-foreground" />
              <span className="min-w-0">
                <span className="block truncate text-[13px] font-medium">
                  {labels.title}
                </span>
                <span className="mt-0.5 block truncate font-mono text-xs leading-4 text-muted-foreground">
                  {labels.compactId}
                </span>
              </span>
            </span>
            <span className="text-xs tabular-nums text-muted-foreground">
              {commit.change_count}
            </span>
          </button>
        )
      })}
    </div>
  )
}
