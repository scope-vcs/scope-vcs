import type { RepoLiveState, RepoParams } from '@/api/types'
import type {
  RequestChecksResponse,
  RequestStateResponse,
  RequestMutationResponse,
  RequestAutoMergeResponse,
  RequestRatingResponse,
  RequestRatingsResponse,
  LinkedRequestResponse,
} from '@/api/types.generated'
import type { RateRequestInput } from '@/api/requests'
import { EmptyState } from '@/components/empty-state'
import { PageContent } from '@/components/page-header'
import { Button } from '@/components/ui/button'
import { Link, useNavigate } from '@tanstack/react-router'
import { ShieldQuestion, Eye, MessageSquare, CirclePlay } from 'lucide-react'
import {
  type ReactNode,
  useMemo,
  useState,
  useId,
} from 'react'
import { RequestSnoozeMenu } from '../workspace/request-snooze-menu'
import type { RequestActionCommand, RequestActionResult } from './request-actions-api'
import type {
  AuthorizeRequestAutoMergeInput,
  CancelRequestAutoMergeInput,
} from '../checks/request-auto-merge-api'
import { loadRequestChildrenForViewer } from '@/routes/-request-state-actions'
import { currentRequestChecks, loadMoreRequestChildren } from './request-state-resource'
import { RequestStackContext } from './request-stack-context'
import { RequestChecksSection } from '../checks/request-checks-section'
import { isOwnerAsk } from '../public-request-model'
import { PublicAskActions } from '../public-requests'
import { RequestDetailHeader } from './request-detail-header'
import {
  requestAskerName,
  requestDetailSections,
  type RequestResolutionProgress,
} from './request-detail-model'
import { RequestDetailsMenu } from './request-details'
import type { RequestActivityPage } from '../discussion/request-discussion-types'
import { RequestActivityTimeline } from './request-activity-timeline'
import { RequestDescription } from './request-description'
import type { UpdateDescriptionInput } from '../discussion/request-discussion-api'
import { RequestContribution } from './request-contribution'
import { RequestLifecycleActions } from './request-lifecycle-actions'
import { RequestMoreMenu } from './request-more-menu'
import { useRequestActions } from './use-request-actions'
import { useRequestChecks, type RequestChecksController } from '../checks/use-request-checks'
import { useRequestAutoMerge } from '../checks/use-request-auto-merge'
import { requestActivityIdentity } from './request-activity-resource'
import { RequestChangesMenu } from '../changes/request-changes-menu'
import {
  RequestAttachmentProvider,
  type RequestAttachmentActions,
} from '../attachments/request-attachment-context'
import { useRequestWorkspace } from '../workspace/request-workspace-context'
import {
  RepositoryRequestDependencyDiffPanel,
  RepositoryRequestDependencyDiffTrigger,
  useRepositoryRequestDependencyDiff,
} from '../../repo-detail/repository-request-dependency-diff'
import './request-detail.css'
import { RequestConfirmDialog } from './request-confirm-dialog'
import {
  requestChecksWorkflowWarning,
  requestPublicChecksNote,
  REQUEST_LINK_WORDS,
  requestStatusMark,
  requestStatusPhrase,
} from './request-labels'
import { LinkedRequestLink } from './request-fact-link'
import { RequestStateMark } from './request-state-mark'

export function RequestUnavailablePage({ params }: { params: RepoParams }) {
  return (
    <PageContent>
      <EmptyState
        action={(
          <Button asChild size="sm" variant="secondary">
            <Link params={params} to="/$owner/$repo/requests">
              Back to requests
            </Link>
          </Button>
        )}
        description="It does not exist, or this account cannot see it. Sign in with an account that has access."
        icon={<ShieldQuestion />}
        title="Request not found"
      />
    </PageContent>
  )
}

type RequestDetailPageProps = {
  discussionOpen: boolean
  childrenError: string | null
  approveChecks: (expectedHeadOid: string) => Promise<RequestChecksResponse>
  authorizeAutoMerge: (input: Pick<
    AuthorizeRequestAutoMergeInput,
    'expected_head_oid' | 'expected_revision_id'
  >) => Promise<RequestAutoMergeResponse>
  attachmentActions: RequestAttachmentActions
  children: ReactNode
  state: RequestStateResponse
  stateError: string | null
  identity: string
  scope: string
  live: RepoLiveState
  loadActivity: (signal: AbortSignal) => Promise<RequestActivityPage>
  loadRatings: (signal: AbortSignal) => Promise<RequestRatingsResponse>
  params: RepoParams
  performAction: (command: RequestActionCommand) => Promise<RequestActionResult>
  cancelAutoMerge: (input: Pick<
    CancelRequestAutoMergeInput,
    'expected_intent_id'
  >) => Promise<RequestAutoMergeResponse>
  rateRequest: (input: RateRequestInput) => Promise<RequestRatingResponse>
  updateDescription: (input: UpdateDescriptionInput) => Promise<RequestMutationResponse>
  viewerId: string | null
}

export function RequestDetailPage(props: RequestDetailPageProps) {
  const {
    approveChecks,
    authorizeAutoMerge,
    cancelAutoMerge,
    children,
    childrenError,
    discussionOpen,
    attachmentActions,
    state,
    stateError,
    identity,
    scope,
    live,
    loadActivity,
    loadRatings,
    params,
    performAction,
    rateRequest,
    updateDescription,
    viewerId,
  } = props
  const [childrenLoading, setChildrenLoading] = useState(false)
  const loadChildren = async () => {
    if (childrenLoading) return
    setChildrenLoading(true)
    try {
      await loadMoreRequestChildren(identity, (cursor, signal) => loadRequestChildrenForViewer({ ...params, request_id: state.detail.request.id, cursor }, viewerId, signal))
    } finally {
      setChildrenLoading(false)
    }
  }
  const { asker, request } = state.detail
  const sections = requestDetailSections(state.detail)
  const publicAsk = viewerId === null && live.repo.access.actor === 'Public' &&
    request.state === 'Asked' && request.change === null ? request.ask : null
  const serverDescription = request.description_markdown
  const activity = {
    identity: request.permissions.can_view_activity
      ? requestActivityIdentity(scope, request.id)
      : null,
    load: loadActivity,
    version: String(request.activity_version),
  }
  const checks = useRequestChecks({
    approve: approveChecks,
    identity,
    checks: state.checks,
  })
  const autoMerge = useRequestAutoMerge({
    authorize: authorizeAutoMerge,
    cancel: cancelAutoMerge,
    identity,
    status: state.auto_merge,
  })
  const requestActions = useRequestActions(performAction)
  const workspace = useRequestWorkspace()
  const [descriptionOverride, setDescriptionOverride] = useState<{
    server: string
    value: string
  } | null>(null)
  const description = descriptionOverride?.server === serverDescription
    ? descriptionOverride.value
    : serverDescription
  const requestParams = useMemo(() => ({
    owner: params.owner,
    repo: params.repo,
    request_id: request.id,
  }), [params.owner, params.repo, request.id])
  const navigate = useNavigate()
  const selected = workspace?.selected?.request.id === request.id ? workspace.selected : null
  const routeParams = { ...params, requestId: request.id }
  const head = request.change?.head_oid
  const matchingChecks = currentRequestChecks(state)
  const revision = state.auto_merge
  const reviewRevision = head && state.viewer && live.repo.access.actor !== 'Public' &&
    revision.request_id === request.id && revision.head_oid === head && revision.revision_id
    ? { head, id: revision.revision_id, storageKey: `scope.review:${identity}` }
    : null
  function toggleDiscussion() {
    void navigate({
      to: '/$owner/$repo/requests/$requestId',
      params: routeParams,
      search: (current) => ({ view: current.view, stack: current.stack, talk: discussionOpen ? undefined : true }),
      resetScroll: false,
    })
  }
  const dependencyDiff = useRepositoryRequestDependencyDiff({
    params,
    repo: live.repo,
    request,
    viewerId,
  })
  async function saveDescription(nextDescription: string, expectedDescription: string) {
    await updateDescription({
      ...requestParams,
      description_markdown: nextDescription,
      expected_description_markdown: expectedDescription,
    })
    setDescriptionOverride({ server: serverDescription, value: nextDescription })
    return true
  }

  return (
    <RequestAttachmentProvider
      actions={attachmentActions}
      live={live}
      requestId={request.id}
      viewerId={viewerId ?? 'anonymous'}
    >
      <div className="min-w-0">
        <RequestDetailHeader
          actions={
            <>
              <RequestDetailsMenu
                actions={requestActions}
                key={identity}
                loadRatings={loadRatings}
                onRate={rateRequest}
                params={requestParams}
                ratingsIdentity={identity}
                detail={state.detail}
              />
              <RequestMoreMenu
                actions={requestActions}
                changeCommands={publicAsk ? null : sections.changeCommands}
                disabled={requestActions.pending !== null || autoMerge.pending !== null}
                key={request.id}
                params={params}
                request={request}
                resolvedBy={state.detail.links.resolved_by}
              />
            </>
          }
          activity={activity.identity ? (
            <RequestActivityTimeline
              activity={activity}
              params={routeParams}
            />
          ) : null}
          checks={matchingChecks}
          detail={state.detail}
          params={params}
          ownerInvitation={publicAsk !== null && isOwnerAsk(live.repo.owner_handle, publicAsk.origin, asker)}
        />
        <div className="review-body">
          {requestActions.error || autoMerge.error || stateError ? (
            <p
              className="border-b border-border px-(--app-inset) py-2 text-sm text-danger-strong"
              role="alert"
            >
              {requestActions.error ?? autoMerge.error ?? stateError}
            </p>
          ) : null}
          <RequestResolvedBy params={params} progress={sections.resolution} requests={state.detail.links.resolved_by} />
          <RequestStackContext key={request.id} detail={state.detail} params={params} childrenLoading={childrenLoading} childrenError={childrenError} onLoadChildren={() => { void loadChildren() }} />
          <div className="min-w-0 pt-4">
            <RequestDescription
              ask={request.ask ? { asker: asker && requestAskerName(asker), text: request.ask.text_markdown } : null}
              canEdit={request.permissions.can_edit_identity}
              description={description}
              onSave={saveDescription}
            />
            {publicAsk && <PublicAskActions cloneUrl={live.repo.git_remote_url} key={identity} params={params} request={request} />}
          </div>
          {sections.checks && !matchingChecks && (
            <p className="py-2 text-xs text-warning-strong">No CI results for this head.</p>
          )}
          <RequestChecksSection
            checks={sections.checks ? matchingChecks : null}
            error={sections.checks ? checks.error : null}
            extraItem={dependencyDiff ? <RepositoryRequestDependencyDiffTrigger diff={dependencyDiff} /> : null}
            extraPanel={dependencyDiff ? <RepositoryRequestDependencyDiffPanel diff={dependencyDiff} /> : null}
            params={params}
          />
          <div className="mt-3 flex flex-wrap items-center justify-between gap-2">
            <div className="-ml-[11px] flex flex-wrap items-center gap-1 max-sm:-ml-[7px]">
              <Button aria-expanded={discussionOpen} className="max-sm:gap-1 max-sm:px-1.5" onClick={toggleDiscussion} size="sm" variant="ghost">
                <MessageSquare /> Discussion
              </Button>
              {sections.changes && (
                <RequestChangesMenu
                  activity={activity}
                  key={reviewRevision?.storageKey}
                  revision={reviewRevision}
                  diffStat={state.detail.diff_stat}
                  params={routeParams}
                />
              )}
            </div>
            <div className="ml-auto flex min-w-0 flex-wrap items-center justify-end gap-2">
              {workspace && selected?.attention.can_set_aside && (
                <RequestSnoozeMenu
                  disabled={workspace.pending}
                  onCustomSnooze={workspace.customSnooze}
                  onSnooze={(until_unix) => workspace.act({ action: 'snooze', until_unix })}
                  requestId={request.id}
                />
              )}
              {workspace && selected?.attention.can_restore && (
                <Button disabled={workspace.pending} onClick={() => workspace.act({ action: 'restore' })} size="sm">Restore</Button>
              )}
              {workspace && selected?.attention.can_claim && (
                <Button disabled={workspace.pending} onClick={() => workspace.act({ action: 'claim' })} size="sm"><Eye /> Claim review</Button>
              )}
              {state.viewer && (live.repo.access.actor === 'Public' || request.author_user_id === state.viewer.id) && (
                <RequestContribution detail={state.detail} params={params} scope={scope} viewer={state.viewer.id} />
              )}
              {sections.checks && matchingChecks && <RequestCiApproval controller={checks} />}
              <RequestLifecycleActions
                actions={requestActions}
                autoMerge={autoMerge}
                request={request}
                viewerId={state.viewer?.id ?? 'anonymous'}
              />
            </div>
          </div>
          {discussionOpen && <div className="mt-3 min-w-0 border-t border-border">{children}</div>}
        </div>
      </div>
    </RequestAttachmentProvider>
  )
}

function RequestCiApproval({ controller }: { controller: RequestChecksController }) {
  const [reviewed, setReviewed] = useState<RequestChecksResponse & { head_oid: string } | null>(null)
  const head = controller.checks.head_oid
  const warning = reviewed && requestChecksWorkflowWarning(reviewed)
  const publicNote = reviewed && requestPublicChecksNote(reviewed)

  return (
    <>
      {controller.checks.can_approve && head ? (
        <Button
          disabled={controller.approving}
          onClick={() => setReviewed({ ...controller.checks, head_oid: head })}
          size="sm"
          type="button"
          variant="secondary"
        >
          <CirclePlay />
          Allow CI to run
        </Button>
      ) : null}
      {reviewed ? (
        <RequestConfirmDialog
          confirmLabel="Allow CI to run"
          onConfirm={() => controller.approve(reviewed.head_oid)}
          onOpenChange={(open) => { if (!open) setReviewed(null) }}
          open
          pending={controller.approving}
          title="Allow CI to run?"
        >
          <p>Run CI for this revision. This does not approve or merge the contribution.</p>
          <p className="break-all font-mono text-xs text-foreground">{reviewed.head_oid}</p>
          {warning ? <p className="text-warning-strong">{warning}</p> : null}
          {publicNote ? <p className="text-warning-strong">{publicNote}</p> : null}
          {controller.error ? <p className="text-danger-strong" role="alert">{controller.error}</p> : null}
        </RequestConfirmDialog>
      ) : null}
    </>
  )
}

function RequestResolvedBy({
  params,
  progress,
  requests,
}: {
  params: RepoParams
  progress: RequestResolutionProgress | null
  requests: readonly LinkedRequestResponse[]
}) {
  const headingId = useId()
  if (requests.length === 0 && !progress) return null
  return (
    <section
      aria-labelledby={headingId}
      className="mt-2 -mb-px border-y border-border px-(--app-inset) py-2.5 text-xs leading-5"
    >
      <div className="flex min-w-0 flex-wrap items-center gap-x-3 gap-y-1">
        <h2 className="text-muted-foreground" id={headingId}>{REQUEST_LINK_WORDS.resolvedBy}</h2>
        {progress ? <ResolutionProgress progress={progress} /> : null}
      </div>
      {requests.length > 0 ? (
        <ul className="mt-1">
          {requests.map((request) => (
            <li className="flex min-w-0 items-start gap-2.5 py-[3px]" key={request.id}>
              <RequestStateMark className="mt-[3px] size-3.5" mark={requestStatusMark(request.status)} />
              <span className="flex min-w-0 flex-wrap gap-x-2.5 [overflow-wrap:anywhere]">
                <LinkedRequestLink className="text-foreground" params={params} request={request} />
                <span className="text-muted-foreground">
                  {request.author ? `${request.author.handle}, ` : null}
                  {requestStatusPhrase(request.status)}
                </span>
              </span>
            </li>
          ))}
        </ul>
      ) : null}
    </section>
  )
}

function ResolutionProgress({ progress }: { progress: RequestResolutionProgress }) {
  const percent = Math.round((progress.merged / progress.total) * 100)
  return (
    <p className="flex min-w-0 items-center gap-2 text-foreground">
      <span
        aria-hidden="true"
        className="h-1 w-20 shrink-0 overflow-hidden rounded-full bg-muted"
      >
        <span className="block h-full rounded-full bg-success" style={{ width: `${percent}%` }} />
      </span>
      <span className="tabular-nums">{progress.label}</span>
    </p>
  )
}
