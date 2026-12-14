import type { CommitDetail, CommitSummary, ReviewDiffRenderBudget, ReviewFileDiff } from '@/api/types'
import type {
  ViewId,
  RequestRevisionListResponse,
  RequestRevisionCommitResponse,
} from '@/api/types.generated'
import type { LoadRequestRevisionDiffInput } from '@/api/requests'
import { Select } from '@/components/ui/select'
import { DiffStatSummary } from '@/components/diff-stat'
import { historyCommitTitle } from '@/features/history/history-row-labels'
import { diffStatOfFiles } from '@/lib/diff-stat'
import { copyText } from '@/lib/clipboard'
import {
  historyDiffCacheKey,
  historyDiffResource,
} from '@/features/history/history-resource-cache'
import { HistoryWorkbench } from '@/features/history/history-workbench'
import {
  resourceToDiffState,
  type CommitDetailState,
  type CommitFileDiffState,
} from '@/features/history/history-state'
import { shortOid } from '@/lib/short-oid'
import { useReviewFileDiffResource } from '@/features/review/review-file-diff-resource'
import { useCachedResource } from '@/lib/use-cached-resource'
import { RelativeTimestamp } from '@/components/timestamp'
import { RequestChangesBodyPending } from './request-changes-body-pending'
import { Link } from '@tanstack/react-router'
import { Copy, MessageSquare } from 'lucide-react'
import { useCallback, useMemo, type ReactNode } from 'react'
import { compactDiscussionSummary } from '../discussion/discussion-preview-text'
import {
  comparisonDiscussionReferenceQuery,
  loadMoreRequestDiscussionReferences,
  reloadDiscussionReferences,
  refreshRequestDiscussionReferences,
  requestDiscussionReferenceIdentity,
  requestDiscussionReferenceResource,
} from './request-changes-discussion-references'
import type { LoadDiscussionsInput } from '../discussion/request-discussion-api'
import { type CreateLineDiscussion, useLineDiscussionAnnotations } from './request-changes-line-discussions-view'
import {
  discussionsForRequestComparison,
  missingRequestCommitFileError,
  requestCommitForListId,
  requestChangesPresentation,
  revisionNotRecorded,
} from './request-changes-model'
import type {
  RequestDiscussion,
  RequestDiscussionPage,
} from '../discussion/request-discussion-types'
import { actorHandle } from '../detail/request-actor'
import { Entrance } from '@/components/entrance'

export type RequestChangesSearch = {
  comparison?: 'request' | 'push' | 'commit'
  commit?: string
  path?: string
  revision?: string
}

const COMPARISONS = [
  { mode: 'request', label: 'Request diff' },
  { mode: 'push', label: 'This push' },
  { mode: 'commit', label: 'Commits' },
] as const

type DiscussionReferenceState = {
  discussions: RequestDiscussion[]
  error: string | null
  incomplete: boolean
  loadMore?: () => void
  retry?: () => void
  settling: boolean
}

export function RequestChangesWorkbench({
  accessScope,
  canCommentOnChange,
  createDiscussion,
  view,
  loadDiff,
  loadDiscussions,
  onSearchChange,
  params,
  repoId,
  reviewAction,
  revisions,
  search,
}: {
  accessScope: string | null
  canCommentOnChange: boolean
  createDiscussion: CreateLineDiscussion
  view: ViewId
  loadDiff: (
    input: LoadRequestRevisionDiffInput,
    signal?: AbortSignal,
  ) => Promise<ReviewFileDiff>
  loadDiscussions: (input: LoadDiscussionsInput) => Promise<RequestDiscussionPage>
  onSearchChange: (search: RequestChangesSearch) => void
  params: { owner: string; repo: string; request_id: string }
  repoId: string
  reviewAction?: ReactNode
  revisions: RequestRevisionListResponse
  search: RequestChangesSearch
}) {
  const model = useRequestChangesModel({
    accessScope,
    view,
    loadDiff,
    onSearchChange,
    params,
    repoId,
    revisions,
    search,
  })
  const discussionReferences = useRequestDiscussionReferences({
    accessScope,
    commitOid: model.selectedCommitOid,
    comparison: model.mode,
    loadDiscussions,
    params,
    revision: model.selectedRevision,
    revisions: revisions.revisions,
  })
  const references = useMemo(
    () => discussionsForRequestComparison(
      discussionReferences.discussions,
      model.selectedRevision,
      model.mode,
      model.selectedCommitOid,
    ),
    [discussionReferences.discussions, model.mode, model.selectedCommitOid, model.selectedRevision],
  )
  const selectedRevisionId = model.selectedRevision?.id ?? null
  const lineComparison = useMemo(
    () => selectedRevisionId && model.selectedFilePath
      ? {
          commitOid: model.selectedCommitOid,
          mode: model.mode,
          path: model.selectedFilePath,
          revisionId: selectedRevisionId,
        }
      : null,
    [model.mode, model.selectedCommitOid, model.selectedFilePath, selectedRevisionId],
  )
  const requestId = params.request_id
  const refreshReferences = useCallback(() => {
    if (accessScope) refreshRequestDiscussionReferences(accessScope, requestId)
  }, [accessScope, requestId])
  const diffAnnotations = useLineDiscussionAnnotations({
    canCommentOnChange,
    comparison: lineComparison,
    createDiscussion,
    diff: model.fileDiffState.diff,
    discussions: discussionReferences.discussions,
    onCreated: refreshReferences,
    params,
  })
  const commitContext = useMemo(
    () => model.selectedRevision ? (
      <RequestRevisionContext
        commit={model.selectedCommitSummary}
        discussions={references}
        discussionReferences={discussionReferences}
        hasEarlierRevisions={revisions.has_earlier_revisions}
        params={params}
        revision={model.selectedRevision}
      />
    ) : undefined,
    [discussionReferences, model.selectedCommitSummary, model.selectedRevision, params, references, revisions.has_earlier_revisions],
  )
  const emptyDescription = model.commitState.status === 'failed'
    ? model.commitState.error
    : 'Changes appear here after the request branch is pushed.'
  const emptyTitle = model.commitState.status === 'failed'
    ? 'Request changes unavailable'
    : 'No request changes yet'

  function selectComparison(mode: (typeof COMPARISONS)[number]['mode']) {
    onSearchChange({
      comparison: mode,
      commit: mode === 'commit' ? model.selectedRevision?.commits.at(-1)?.oid : undefined,
      revision: model.selectedRevision?.id,
    })
  }

  return (
    <>
      <nav aria-label="Comparison" className="mt-3 mb-1.5 flex flex-wrap items-center gap-2 px-(--app-inset) text-xs">
        <Select
          aria-label="Comparison"
          className="@[30rem]:hidden"
          onChange={(event) => {
            const choice = COMPARISONS[event.currentTarget.selectedIndex]
            if (choice) selectComparison(choice.mode)
          }}
          value={model.mode}
        >
          {COMPARISONS.map(({ mode, label }) => (
            <option disabled={mode === 'commit' && !model.selectedRevision?.commits.length} key={mode} value={mode}>{label}</option>
          ))}
        </Select>
        <div className="hidden flex-wrap gap-1 rounded-md bg-secondary p-0.5 @[30rem]:flex">
          {COMPARISONS.map(({ mode, label }) => (
            <button
              aria-current={model.mode === mode ? 'page' : undefined}
              className="min-h-8 rounded-md px-1.5 font-medium text-muted-foreground hover:bg-muted hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring disabled:opacity-50 aria-[current]:bg-card aria-[current]:text-foreground aria-[current]:shadow-[var(--shadow-card)] pointer-coarse:min-h-10 @[24rem]:px-2.5"
              disabled={mode === 'commit' && !model.selectedRevision?.commits.length}
              key={mode}
              onClick={() => selectComparison(mode)}
              type="button"
            >
              {label}
            </button>
          ))}
        </div>
        {reviewAction}
      </nav>
      {discussionReferences.settling ? (
        <RequestChangesBodyPending />
      ) : (
        <HistoryWorkbench
          commitContext={commitContext}
          commitState={model.commitState}
          commits={model.commits}
          diffAnnotations={diffAnnotations}
          diffIdentity={model.diffIdentity}
          emptyDescription={emptyDescription}
          emptyTitle={emptyTitle}
          fileDiffState={model.fileDiffState}
          header={model.selectedRevision ? (
            <>
              <RequestRevisionHeader
                commit={model.commitState.commit}
                push={model.mode === 'push'}
                revision={model.selectedRevision}
                summary={model.commitState.commit && model.selectedCommitSummary}
              />
              {revisions.comparison?.inspection === 'Incomplete' ? (
                <p role="status" className="px-(--app-inset) py-2 text-xs text-muted-foreground">
                  This comparison’s file inspection is incomplete. Showing the available files.
                </p>
              ) : null}
            </>
          ) : undefined}
          onRetryDiff={model.retryDiff}
          onSelectCommit={model.selectCommit}
          onSelectFile={model.selectFile}
          selectedCommitId={model.selectedCommitId}
          selectedFilePath={model.selectedFilePath}
        />
      )}
    </>
  )
}

function useRequestDiscussionReferences({
  accessScope,
  commitOid,
  comparison,
  loadDiscussions,
  params,
  revision,
  revisions,
}: {
  accessScope: string | null
  commitOid: string | null
  comparison: 'request' | 'push' | 'commit'
  loadDiscussions: (input: LoadDiscussionsInput) => Promise<RequestDiscussionPage>
  params: { owner: string; repo: string; request_id: string }
  revision: RequestRevisionListResponse['revisions'][number] | null
  revisions: RequestRevisionListResponse['revisions']
}): DiscussionReferenceState {
  const query = revision
    ? comparisonDiscussionReferenceQuery(params, revisions, revision, comparison, commitOid)
    : null
  const identity = query && accessScope
    ? requestDiscussionReferenceIdentity(accessScope, params.request_id, query.key)
    : null
  const input = query?.input
  const reload = useCallback(() => {
    if (!identity || !input) throw new Error('Select a request revision.')
    return reloadDiscussionReferences(identity, (cursor) => loadDiscussions({ ...input, cursor }))
  }, [identity, input, loadDiscussions])
  const page = useCachedResource({
    fallbackError: 'Discussion references are unavailable.',
    identity,
    load: reload,
    resource: requestDiscussionReferenceResource,
  })
  const loadMore = useCallback(() => {
    if (!identity || !input) return
    void loadMoreRequestDiscussionReferences(
      identity,
      (cursor) => loadDiscussions({ ...input, cursor }),
    )
  }, [identity, input, loadDiscussions])
  const retry = page.retry
  return {
    discussions: page.value?.discussions ?? [],
    error: page.error,
    incomplete: page.value !== null && page.value.next_cursor !== null,
    loadMore: page.status === 'loaded' && page.value.next_cursor && !page.refreshing && !page.error
      ? loadMore
      : undefined,
    retry: page.status === 'failed' || page.status === 'loaded' && page.error
      ? retry
      : undefined,
    settling: identity !== null && page.status === 'loading',
  }
}

function useRequestChangesModel({
  accessScope,
  view,
  loadDiff,
  onSearchChange,
  params,
  repoId,
  revisions,
  search,
}: {
  accessScope: string | null
  view: ViewId
  loadDiff: (
    input: LoadRequestRevisionDiffInput,
    signal?: AbortSignal,
  ) => Promise<ReviewFileDiff>
  onSearchChange: (search: RequestChangesSearch) => void
  params: { owner: string; repo: string; request_id: string }
  repoId: string
  revisions: RequestRevisionListResponse
  search: RequestChangesSearch
}) {
  const orderedRevisions = revisions.revisions
  const {
    aggregate,
    commits,
    error: inspectionError,
    mode,
    selectedCommit,
    selectedCommitId,
    selectedCommitOid,
    selectedCommitSummary,
    selectedFile,
    selectedFilePath,
    selectedRevision,
  } = useMemo(
    () => requestChangesPresentation(revisions, search, view, repoId),
    [revisions, search, view, repoId],
  )
  const selectedRevisionId = selectedRevision?.id ?? null
  const generation = selectedCommitOid ? `${selectedRevision?.position ?? 0}` : `${aggregate?.base_oid ?? ''}:${aggregate?.head_oid ?? ''}`
  const revisionKey = `request:${params.request_id}:${selectedRevision?.id ?? 'none'}:${mode}`
  const diffIdentity = accessScope && selectedCommit && selectedFile && selectedRevision
    ? historyDiffCacheKey({
        scope: accessScope,
        view,
        commit: selectedCommit.projected_id,
        generation,
        newOid: selectedFile.new_oid,
        oldOid: selectedFile.old_oid,
        path: selectedFile.path,
        repoId,
        revisionKey,
      })
    : null
  const loadSelectedDiff = useCallback(
    async (budget: ReviewDiffRenderBudget, signal: AbortSignal) => {
      if (!selectedRevisionId || !selectedFilePath || mode === 'commit' && !selectedCommitOid) {
        throw new Error('Select a changed file.')
      }
      return loadDiff({
        ...params,
        budget,
        comparison: mode,
        commit_oid: selectedCommitOid ?? undefined,
        path: selectedFilePath,
        revision_id: selectedRevisionId,
      }, signal)
    },
    [loadDiff, params, selectedCommitOid, selectedFilePath, selectedRevisionId, mode],
  )
  const diffResource = useReviewFileDiffResource({
    fallbackError: 'Request file diff is unavailable.',
    identity: diffIdentity,
    load: loadSelectedDiff,
    resource: historyDiffResource,
  })
  const commitState: CommitDetailState = inspectionError
    ? { commit: null, error: inspectionError, status: 'failed' }
    : selectedCommit
      ? { commit: selectedCommit, error: null, status: 'loaded' }
      : { commit: null, error: null, status: 'idle' }
  const fileDiffState: CommitFileDiffState =
    selectedFilePath && selectedCommit && !selectedFile
      ? {
          diff: null,
          error: selectedCommitSummary
            ? missingRequestCommitFileError(selectedCommitSummary)
            : 'This file is not part of the selected comparison.',
          status: 'failed',
        }
      : resourceToDiffState(diffResource)

  return {
    commits,
    commitState,
    mode,
    diffIdentity,
    fileDiffState,
    retryDiff: selectedFilePath && selectedCommit && !selectedFile
      ? undefined
      : diffResource.retry,
    selectCommit: (commit: CommitSummary) => {
      const selected = requestCommitForListId(orderedRevisions, commit.projected_id)
      if (selected) onSearchChange({ comparison: mode, commit: selected.commitOid, revision: selected.revision.id })
    },
    selectFile: (path: string) =>
      onSearchChange({ ...search, path, revision: selectedRevision?.id }),
    selectedCommitId: selectedCommit?.projected_id ?? selectedCommitId,
    selectedCommitOid,
    selectedCommitSummary,
    selectedFilePath,
    selectedRevision,
  }
}

function RequestRevisionHeader({
  commit,
  push,
  revision,
  summary,
}: {
  commit: CommitDetail | null
  push: boolean
  revision: RequestRevisionListResponse['revisions'][number]
  summary: RequestRevisionCommitResponse | null
}) {
  const oid = commit?.logical_commit_id
  const stat = commit && diffStatOfFiles(commit)
  const title = push && revision.commits.length === 1 && revision.commits[0]?.oid === oid
    ? revision.commits[0] : summary
  return (
    <header className="px-(--app-inset)">
      {title && <h2 className="mb-1.5 text-base font-semibold wrap-anywhere">{historyCommitTitle(title)}</h2>}
      <div className="flex flex-wrap items-center gap-x-3 gap-y-1 text-xs text-muted-foreground">
        <span className="wrap-anywhere">
          {summary?.author ?? actorHandle(revision.actor)}
          {' · '}<RelativeTimestamp value={summary?.authored_at_unix ?? revision.created_at_unix} />
        </span>
        {oid && (
          <button
            aria-label="Copy commit ID"
            className="flex min-h-7 items-center gap-1.5 rounded font-mono hover:text-foreground focus-visible:outline-2 focus-visible:outline-ring"
            onClick={() => void copyText(oid)}
            title={oid}
            type="button"
          >
            {shortOid(oid)}
            <Copy aria-hidden="true" className="size-3.5" />
          </button>
        )}
        {stat && <DiffStatSummary detail="exact" stat={stat} />}
      </div>
    </header>
  )
}

function RequestRevisionContext({
  commit,
  discussionReferences,
  discussions,
  hasEarlierRevisions,
  params,
  revision,
}: {
  commit: RequestRevisionListResponse['revisions'][number]['commits'][number] | null
  discussionReferences: DiscussionReferenceState
  discussions: RequestDiscussion[]
  hasEarlierRevisions: boolean
  params: { owner: string; repo: string; request_id: string }
  revision: RequestRevisionListResponse['revisions'][number]
}) {
  return (
    <div className="mt-1 text-xs text-muted-foreground empty:hidden">
      {revision.inspection !== 'Complete' || hasEarlierRevisions ? (
        <p>
          {[
            revision.inspection === 'Incomplete'
              ? 'Commit inspection for this revision is incomplete.'
              : null,
            revision.inspection === 'Unavailable' ? revisionNotRecorded : null,
            hasEarlierRevisions ? 'Earlier request revisions are omitted.' : null,
          ].filter(Boolean).join(' ')}
        </p>
      ) : null}
      {commit?.files_truncated ? (
        <p className="mt-2">
          Showing {commit.files.length} of {commit.change_count} changed files because the file list is bounded.
        </p>
      ) : null}
      {discussions.length > 0 ? (
        <Entrance
          aria-label="Related discussions"
          className="mt-2 space-y-2"
        >
          {discussions.map((discussion) => (
            <Link
              className="flex min-w-0 items-center gap-2 text-foreground underline-offset-4 hover:underline"
              hash={`discussion-${discussion.id}`}
              key={discussion.id}
              params={{
                owner: params.owner,
                repo: params.repo,
                requestId: params.request_id,
              }}
              search={{ discussion: discussion.id }}
              to="/$owner/$repo/requests/$requestId"
            >
              <MessageSquare className="size-3.5 shrink-0" />
              <span className="truncate">{compactDiscussionSummary(discussion.body_markdown)}</span>
              <span className="ml-auto shrink-0 text-muted-foreground">
                {discussion.anchor?.latest?.kind === 'outdated' && discussion.anchor.latest.revision_id === revision.id
                  ? 'Outdated · '
                  : null}
                {discussion.status === 'Resolved' ? 'Resolved' : 'Open'}
              </span>
            </Link>
          ))}
        </Entrance>
      ) : null}
      {discussionReferences.error ? (
        <div className="mt-3 flex items-center gap-2">
          <span>{discussionReferences.error}</span>
          <button
            className="font-medium text-foreground underline-offset-4 hover:underline"
            onClick={discussionReferences.retry}
            type="button"
          >
            Retry
          </button>
        </div>
      ) : null}
      {discussionReferences.incomplete ? (
        <div className="mt-3 flex flex-wrap items-center gap-2">
          <span>More discussions available</span>
          {discussionReferences.loadMore ? (
            <button
              className="font-medium text-foreground underline-offset-4 hover:underline"
              onClick={discussionReferences.loadMore}
              type="button"
            >
              Load more
            </button>
          ) : null}
        </div>
      ) : null}
    </div>
  )
}
