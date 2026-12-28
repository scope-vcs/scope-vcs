import type { RequestParams, ReviewFileDiff } from '@/api/types'
import type { RepoSummaryResponse, RequestRevisionListResponse, ViewId } from '@/api/types.generated'
import type { LoadRequestRevisionDiffInput } from '@/api/requests'
import { historyDiffResource } from '@/features/history/history-resource-cache'
import { routeDataDeadline, settlesBy } from '@/lib/route-data'
import type { LoadDiscussionsInput } from '../discussion/request-discussion-api'
import type { RequestDiscussionPage } from '../discussion/request-discussion-types'
import {
  comparisonDiscussionReferenceQuery,
  requestDiscussionReferenceIdentity,
  requestDiscussionReferenceResource,
} from './request-changes-discussion-references'
import { requestChangesPresentation } from './request-changes-model'
import { requestChangesSelectedDiff } from './request-changes-selected-diff'
import type { RequestChangesSearch } from './request-changes-search'

const FIRST_PAGE_EXTRA_WAIT_MS = 300
const MOST_FILES_DRAWN_BY_SERVER = 100

export async function loadRequestChangesFirstPage({ loadDiff, loadDiscussions, params, repo, revisions, scope, search }: {
  loadDiff: (input: LoadRequestRevisionDiffInput, signal: AbortSignal) => Promise<ReviewFileDiff>
  loadDiscussions: (input: LoadDiscussionsInput) => Promise<RequestDiscussionPage>
  params: RequestParams
  repo: Pick<RepoSummaryResponse, 'id'> & { access: { view: ViewId } }
  revisions: RequestRevisionListResponse
  scope: string
  search: RequestChangesSearch
}) {
  const { view } = repo.access
  const shown = requestChangesPresentation(revisions, search, view, repo.id)
  if ((shown.selectedCommit?.files.length ?? 0) > MOST_FILES_DRAWN_BY_SERVER) return
  const references = shown.selectedRevision
    && comparisonDiscussionReferenceQuery(params, revisions.revisions, shown.selectedRevision, shown.mode, shown.selectedCommitOid)
  const diff = requestChangesSelectedDiff({ params, repoId: repo.id, scope, shown, view })
  await settlesBy(Math.min(routeDataDeadline(), Date.now() + FIRST_PAGE_EXTRA_WAIT_MS), Promise.all([
    references && requestDiscussionReferenceResource.ensure(
      requestDiscussionReferenceIdentity(scope, params.request_id, references.key),
      '',
      () => loadDiscussions(references.input),
    ),
    diff && historyDiffResource.ensure(diff.identity, 'standard', (signal) =>
      loadDiff({ ...diff.input, budget: 'standard', plain: true }, signal)),
  ]))
}
