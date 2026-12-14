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
            <CommitList
              commits={commits}
              onSelectCommit={onSelectCommit}
              selectedCommitId={selectedCommitId}
            />
          ) : null}
          <CommitDetailPanel
            commitContext={commitContext}
            commitState={commitState}
            diffAnnotations={diffAnnotations}
            diffIdentity={diffIdentity}
            diffScrollTop={readHistoryDiffScroll(diffIdentity)}
            fileDiffState={fileDiffState}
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
    <nav aria-label="Commits in this revision" className="mt-2 flex max-h-40 flex-wrap gap-1 overflow-y-auto px-(--app-inset)">
      {commits.map((commit) => {
        const labels = historyRowLabels(commit)
        const selected = selectedCommitId === commit.projected_id
        return (
          <button
            aria-current={selected ? 'true' : undefined}
            aria-label={labels.ariaLabel}
            className={cn(
              'flex min-h-8 min-w-0 items-center gap-1.5 rounded-md px-2 text-xs hover:bg-muted focus-visible:outline-2 focus-visible:-outline-offset-2 focus-visible:outline-ring pointer-coarse:min-h-10',
              selected ? 'bg-muted' : 'text-muted-foreground',
            )}
            key={commit.projected_id}
            onClick={() => onSelectCommit(commit)}
            title={commit.logical_commit_id}
            type="button"
          >
            <GitCommit aria-hidden="true" className="size-3.5 shrink-0" />
            <span className="truncate">{labels.title}</span>
            <code className="text-muted-foreground">{labels.compactId}</code>
          </button>
        )
      })}
    </nav>
  )
}
