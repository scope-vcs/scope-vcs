import { displayRouteFilePath } from '../../../lib/route-file'
import type { CommitDetail, CommitSummary } from '@/api/types'
import type { RequestComparisonMode, RequestRevisionListResponse, ViewId } from '@/api/types.generated'
import { exactCount } from '../../../lib/diff-stat'
import type { RequestDiscussion } from '../discussion/request-discussion-types'

export const revisionNotRecorded =
  'This revision was pushed before the repository moved to native Scope VCS, so its changes weren’t kept.'

type RequestChangeSelection = {
  commit?: string
  revision?: string
}

export function requestChangeSelection(
  revisions: RequestRevisionListResponse['revisions'],
  reviewRevisionId: RequestRevisionListResponse['review_revision_id'],
  search: RequestChangeSelection,
) {
  const selectedRevisionId = search.revision ?? reviewRevisionId
  const revision = selectedRevisionId
    ? revisions.find(({ id }) => id === selectedRevisionId) ?? null
    : null
  const commit = revision
    ? search.commit && revision.commits.some(({ oid }) => oid === search.commit)
      ? search.commit
      : revision.commits.at(-1)?.oid ?? null
    : null
  const error = selectionError(revision, commit, search, selectedRevisionId)
  return {
    commit,
    error,
    revision,
  }
}

function selectionError(
  revision: RequestRevisionListResponse['revisions'][number] | null,
  commit: string | null,
  search: RequestChangeSelection,
  selectedRevisionId: string | null | undefined,
) {
  if (!revision) {
    return selectedRevisionId
      ? 'This revision or commit is not part of the request.'
      : null
  }
  if (search.commit && commit !== search.commit) {
    return 'This revision or commit is not part of the request.'
  }
  if (commit) return null
  if (revision.inspection === 'Unavailable') return revisionNotRecorded
  if (revision.inspection === 'Incomplete') {
    return 'This revision’s commit inspection is incomplete.'
  }
  return 'No commits in this revision are visible to you.'
}

function orderedRequestCommits(
  revisions: RequestRevisionListResponse['revisions'],
): CommitSummary[] {
  return [...revisions].reverse().flatMap((revision) =>
    [...revision.commits].reverse().map((commit) => ({
      author: commit.author,
      change_count: commit.change_count,
      logical_commit_id: commit.oid,
      message: commit.message,
      projected_id: requestRevisionCommitId(revision.id, commit.oid),
    })))
}

export function requestRevisionPin(
  revision: RequestRevisionListResponse['revisions'][number] | null,
  commit: string | null,
  pinnedRevisionId: string | undefined,
): RequestChangeSelection | null {
  if (pinnedRevisionId || !revision) return null
  return {
    commit: commit ?? undefined,
    revision: revision.id,
  }
}

function requestRevisionCommitId(revisionId: string, commitOid: string) {
  return `${revisionId}:${commitOid}`
}

export function requestCommitForListId(
  revisions: RequestRevisionListResponse['revisions'],
  listId: string,
) {
  for (const revision of revisions) {
    const commit = revision.commits.find(({ oid }) =>
      requestRevisionCommitId(revision.id, oid) === listId)
    if (commit) return { commitOid: commit.oid, revision }
  }
  return null
}

export function missingRequestFileError(
  { files_truncated }: Pick<CommitDetail, 'files_truncated'>,
  mode: RequestComparisonMode,
) {
  if (files_truncated) return 'This file is not in the list. Some changed files were left out of it.'
  return `This file is not part of the selected ${mode === 'commit' ? 'commit' : 'comparison'}.`
}

export function leftOutFilesNote({ change_count, files, files_truncated }: CommitDetail) {
  if (!files_truncated) return null
  const listed = exactCount(files.length)
  return change_count > files.length
    ? `Showing ${listed} of ${exactCount(change_count)} changed files.`
    : `Showing only ${listed} changed files. There are more.`
}

export function latestRequestRevision(revisions: RequestRevisionListResponse['revisions']) {
  return revisions.reduce<RequestRevisionListResponse['revisions'][number] | null>(
    (latest, revision) => !latest || revision.position > latest.position ? revision : latest,
    null,
  )
}

export function discussionsForRequestComparison(
  discussions: RequestDiscussion[],
  revision: RequestRevisionListResponse['revisions'][number] | null,
  mode: RequestComparisonMode,
  commitOid: string | null,
) {
  if (!revision) return []
  return discussions
    .filter((discussion) => {
      const anchor = discussion.anchor
      if (!anchor) return false
      if (anchor.revision_id !== revision.id) {
        return mode === 'request' && anchor.latest?.revision_id === revision.id
      }
      if (!commitOid) return anchor.commit_oid === null
      if (anchor.commit_oid) return anchor.commit_oid === commitOid
      return commitOid === revision.commits.at(-1)?.oid
    })
    .sort((left, right) => left.opened_position - right.opened_position)
}

export function requestChangesPresentation(
  revisions: RequestRevisionListResponse,
  search: RequestChangeSelection & { comparison?: RequestComparisonMode; path?: string },
  view: ViewId,
  repoId: string,
) {
  const selection = requestChangeSelection(revisions.revisions, revisions.review_revision_id, search)
  const selectedRevision = selection.revision
  const mode = search.comparison ?? (search.commit ? 'commit' : revisions.comparison?.mode ?? 'request')
  const comparison = revisions.comparison
  const aggregate = selectedRevision && comparison?.revision_id === selectedRevision.id && comparison.mode === mode
    && (mode !== 'commit' || comparison.head_oid === selection.commit)
    ? comparison : null
  const usesCommitFiles = mode === 'commit'
  const commits = orderedRequestCommits(selectedRevision ? [selectedRevision] : [])
  const selectedCommitOid = usesCommitFiles ? selection.commit : null
  const selectedCommitId = selectedRevision && selectedCommitOid
    ? requestRevisionCommitId(selectedRevision.id, selectedCommitOid)
    : null
  const commitSummary = selectedRevision?.commits.find(
    ({ oid }) => oid === selectedCommitOid,
  ) ?? null
  const selectedCommitSummary = commitSummary && aggregate
    ? {
        ...commitSummary,
        files: aggregate.files,
        files_truncated: aggregate.inspection !== 'Complete',
      }
    : commitSummary
  const selectedCommit = usesCommitFiles && selectedRevision && selectedCommitSummary
    ? commitDetail(selectedRevision.id, selectedCommitSummary, view, repoId)
    : aggregate && selectedRevision ? comparisonDetail(aggregate, selectedRevision, view, repoId) : null
  const error = aggregate?.inspection === 'Unavailable'
    ? 'This comparison could not be inspected.'
    : usesCommitFiles || !selectedRevision
      ? selection.error
      : !aggregate
        ? selectedRevision.inspection === 'Unavailable'
          ? revisionNotRecorded
          : 'This comparison could not be inspected.'
        : null
  const selectedFilePath = error ? null : search.path ?? selectedCommit?.files[0]?.path ?? null
  const selectedFile = selectedCommit?.files.find(({ path }) => path === selectedFilePath) ?? null
  return {
    aggregate,
    selectedFile,
    selectedFilePath,
    commits: usesCommitFiles ? commits : selectedCommit ? [selectedCommit] : [],
    error,
    mode,
    selectedCommit,
    selectedCommitId,
    selectedCommitOid,
    selectedCommitSummary,
    selectedRevision,
  }
}

function commitDetail(
  revisionId: string,
  commit: RequestRevisionListResponse['revisions'][number]['commits'][number],
  view: ViewId,
  repoId: string,
): CommitDetail {
  return {
    view,
    author: commit.author,
    change_count: commit.change_count,
    files_truncated: commit.files_truncated,
    files: commit.files.map((file) => ({
      ...file,
      path: `/${displayRouteFilePath(file.path)}`,
    })),
    logical_commit_id: commit.oid,
    message: commit.message,
    projected_id: requestRevisionCommitId(revisionId, commit.oid),
    repo_id: repoId,
  }
}

function comparisonDetail(
  comparison: NonNullable<RequestRevisionListResponse['comparison']>,
  revision: RequestRevisionListResponse['revisions'][number],
  view: ViewId,
  repoId: string,
): CommitDetail {
  const compared = comparison.mode === 'request'
    ? revision.commits.find(({ oid }) => oid === comparison.head_oid)
    : undefined
  return {
    view,
    repo_id: repoId,
    projected_id: `${comparison.revision_id}:${comparison.mode}:${comparison.base_oid}:${comparison.head_oid}`,
    logical_commit_id: comparison.head_oid ?? '',
    author: null,
    message: comparison.mode === 'request' ? 'Request layer' : 'Changes in this push',
    change_count: compared?.change_count ?? comparison.files.length,
    files_truncated: comparison.inspection !== 'Complete',
    files: comparison.files.map((file) => ({ ...file, path: `/${displayRouteFilePath(file.path)}` })),
  }
}
