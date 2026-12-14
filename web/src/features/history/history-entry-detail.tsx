import { PanelState } from '@/components/empty-state'
import { PendingSurface } from '@/components/pending-surface'
import { AbsoluteTimestamp } from '@/components/timestamp'
import type { CachedResource } from '@/lib/use-cached-resource'
import { useChangedFileNavigation, type ChangedFilesProps } from './changed-files-workbench'
import { HistoryEntryChanges } from './history-entry-changes'
import { UpdateDetailSkeleton } from './update-detail-skeleton'
import {
  compactHistorySourceId,
  historyCommitTitle,
  historyEntryCountLabel,
  historyEntryKindLabel,
} from './history-row-labels'
import type { HistoryVisibilityChange } from './changed-paths-model'
import { useRepoViews } from '@/features/repo-detail/repo-layout-context'
import type { HistoryEntryDetailResponse, ViewsTransition } from '@/api/types.generated'
import type { RepoViews } from '@/api/repo-views'
import type { ReactNode } from 'react'
import { Entrance } from '@/components/entrance'
import { shortOid } from '../../lib/short-oid'
import { viewsTransitionChanges } from './views-transition-model'

export function HistoryEntryDetailPanel(props: ChangedFilesProps & {
  resource: CachedResource<HistoryEntryDetailResponse>
  onRetryDetail: () => void
  onSelectVisibility: (change: HistoryVisibilityChange) => void
  selectedVisibilityId: string | null
}) {
  const { resource, onCloseDiff, onRetryDetail, selectedFilePath } = props
  const navigation = useChangedFileNavigation(onCloseDiff, selectedFilePath === null)
  const views = useRepoViews()
  if (resource.status === 'loading') {
    return (
      <PendingSurface label="Loading update details" onRetry={onRetryDetail}>
        <UpdateDetailSkeleton />
      </PendingSurface>
    )
  }
  if (resource.status === 'failed') {
    return (
      <PanelState onRetry={onRetryDetail} tone="error">
        <span>{resource.error}</span>
      </PanelState>
    )
  }
  if (!resource.value) return null
  const detail = resource.value
  const body = detail.message.split('\n').slice(1).join('\n').trim()
  return (
    <Entrance className="min-w-0">
      <header className="border-b border-border px-(--app-inset) py-5">
        <h1 className="wrap-anywhere text-2xl font-semibold leading-8 tracking-tight">
          {historyCommitTitle(detail)}
        </h1>
        {body && (
          <p className="mt-2 max-w-prose text-sm whitespace-pre-wrap wrap-anywhere">{body}</p>
        )}
        <p className="mt-2 flex flex-wrap items-center gap-x-2 gap-y-1 text-xs text-muted-foreground">
          {metadataItems(detail, views).map(({ key, node }, index) => (
            <span className="flex min-w-0 items-center gap-2 wrap-anywhere" key={key}>
              {index > 0 ? <span aria-hidden="true">·</span> : null}
              {node}
            </span>
          ))}
        </p>
      </header>
      <ViewsChanges transition={detail.views} />
      <NativeCommits detail={detail} />
      <HistoryEntryChanges {...props} detail={detail} navigation={navigation} />
    </Entrance>
  )
}

function metadataItems(
  detail: HistoryEntryDetailResponse,
  views: RepoViews,
): { key: string; node: ReactNode }[] {
  const count = historyEntryCountLabel(detail, detail.view, views)
  return [
    { key: 'kind', node: historyEntryKindLabel(detail.kind) },
    detail.author ? { key: 'author', node: detail.author } : null,
    detail.occurred_at_unix === null
      ? null
      : { key: 'occurred', node: <AbsoluteTimestamp value={detail.occurred_at_unix} /> },
    {
      key: 'source',
      node: (
        <span className="select-all font-mono text-xs" title={detail.source_id}>
          {compactHistorySourceId(detail.source_id)}
        </span>
      ),
    },
    count === '' ? null : { key: 'count', node: count },
  ].filter((item) => item !== null)
}

function NativeCommits({ detail }: { detail: HistoryEntryDetailResponse }) {
  const views = useRepoViews()
  const rows = historyNativeCommitRows(detail)
  if (rows.length === 0) return null
  const heading = historyNativeCommitsHeading(detail, views)
  return (
    <details className="border-b border-border">
      <summary className="cursor-pointer px-(--app-inset) py-3 text-sm font-medium">{heading} ({rows.length})</summary>
      <ol className="divide-y divide-border">
        {rows.map((row) => (
          <li className="grid grid-cols-[auto_minmax(0,1fr)] items-baseline gap-x-3 px-(--app-inset) py-2 text-xs" key={row.oid}>
            <span className="select-all font-mono text-xs text-muted-foreground" title={row.oid}>
              {row.shortOid}
            </span>
            <span className="flex min-w-0 flex-wrap items-baseline justify-between gap-x-3 gap-y-0.5">
              <span className="min-w-0 break-words text-foreground">{row.title}</span>
              <span className="min-w-0 break-words text-muted-foreground">
                {row.author} · {row.fileCount}
              </span>
            </span>
          </li>
        ))}
      </ol>
    </details>
  )
}

type HistoryNativeCommitRow = {
  oid: string
  shortOid: string
  title: string
  author: string
  fileCount: string
}

function historyNativeCommitsHeading(
  detail: Pick<HistoryEntryDetailResponse, 'native_commits'>,
  views: Pick<RepoViews, 'name'>,
) {
  return detail.native_commits
    ? `Original request commits from the ${views.name(detail.native_commits.view)} view`
    : 'Request commits'
}

function historyNativeCommitRows(
  detail: Pick<HistoryEntryDetailResponse, 'native_commits'>,
): HistoryNativeCommitRow[] {
  return (detail.native_commits?.commits ?? []).map((commit) => ({
    oid: commit.oid,
    shortOid: shortOid(commit.oid),
    title: historyCommitTitle(commit),
    author: commit.author,
    fileCount: `${commit.files.length} ${commit.files.length === 1 ? 'file' : 'files'}`,
  }))
}

function ViewsChanges({ transition }: { transition: ViewsTransition | null }) {
  const changes = transition ? viewsTransitionChanges(transition) : []
  if (changes.length === 0) return null
  return (
    <section aria-label="Views changes" className="border-b border-border">
      <h2 className="px-(--app-inset) pt-3 pb-1 text-sm font-medium">Views changes</h2>
      <ul className="divide-y divide-border">
        {changes.map((change) => (
          <li className="px-(--app-inset) py-2 text-xs" key={change}>{change}</li>
        ))}
      </ul>
    </section>
  )
}
