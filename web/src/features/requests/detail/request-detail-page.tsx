import { reviewRevisionFor } from '../changes/request-review-checkpoint'
import type { RepoLiveState, RepoParams } from '@/api/types'
import type {
  RequestChecksResponse,
  RequestPresentation,
  RequestDetailResponse,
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
import { Link } from '@tanstack/react-router'
import { toast } from 'sonner'
import { ShieldQuestion, CirclePlay } from 'lucide-react'
import {
  type ReactNode,
  useEffect,
  useMemo,
  useState,
  useId,
} from 'react'
import type { RequestActionCommand, RequestActionResult } from './request-actions-api'
import type {
  AuthorizeRequestAutoMergeInput,
  CancelRequestAutoMergeInput,
} from '../checks/request-auto-merge-api'
import { loadRequestChildrenForViewer } from '@/routes/-request-state-actions'
import { RequestContribution } from './request-contribution'
import { RequestMainConflicts } from './request-main-conflicts'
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
import { PresentationView } from '../presentation/request-presentation'
import { actorHandle } from './request-actor'
import { requestChecksSummary } from '../checks/request-check-rows'
import { RequestDescription } from './request-description'
import type { UpdateDescriptionInput } from '../discussion/request-discussion-api'
import { RequestLifecycleActions, type MergePreview } from './request-lifecycle-actions'
import { RequestCreateDialog } from '../workspace/request-create-dialog'
import { RequestApproaches, ApproachFacts } from './request-approaches'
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
import { Entrance } from '@/components/entrance'
import { RequestConfirmDialog } from './request-confirm-dialog'
import { RequestCiApprovalFacts } from '../checks/request-ci-approval'
import {
  REQUEST_LINK_WORDS,
  requestMergeabilityLabel,
  requestPublicChecksNote,
  requestStateMark,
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
  focusedDiscussionId?: string
  presentation: RequestPresentation | null
  preview: boolean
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
  useEffect(() => {
    if (!stateError) return
    const id = toast.error(stateError, { duration: Infinity })
    return () => { toast.dismiss(id) }
  }, [stateError])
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
  const [mergePreview, setMergePreview] = useState<MergePreview | null>(null)
  const lifecycle = { actions: requestActions, autoMerge, request, viewerId: state.viewer?.id ?? 'anonymous', mergePreview, setMergePreview }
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
  const dependencyDiff = useRepositoryRequestDependencyDiff({
    params,
    repo: live.repo,
    request,
    viewerId,
  })
  const matchingChecks = currentRequestChecks(state)
  const reviewRevision = reviewRevisionFor(state, identity, live.repo.access.actor === 'Public')

  async function saveDescription(nextDescription: string, expectedDescription: string) {
    await updateDescription({
      ...requestParams,
      description_markdown: nextDescription,
      expected_description_markdown: expectedDescription,
    })
    setDescriptionOverride({ server: serverDescription, value: nextDescription })
    return true
  }

  const descriptionSection = (
    <RequestDescription
      ask={request.ask ? { asker: asker && requestAskerName(asker), text: request.ask.text_markdown } : null}
      canEdit={request.permissions.can_edit_identity}
      description={description}
      onSave={saveDescription}
    />
  )
  const changesMenu = (
    <RequestChangesMenu
      activity={activity}
      key={reviewRevision?.storageKey}
      revision={reviewRevision}
      diffStat={request.closed_at_unix === null ? state.detail.diff_stat : null}
      params={{ ...params, requestId: request.id }}
    />
  )
  const checksSection = (
    <RequestChecksSection
      checks={sections.checks ? matchingChecks : null}
      error={sections.checks ? checks.error : null}
      extraItem={dependencyDiff ? <RepositoryRequestDependencyDiffTrigger diff={dependencyDiff} /> : null}
      extraPanel={dependencyDiff ? <RepositoryRequestDependencyDiffPanel diff={dependencyDiff} /> : null}
      params={params}
    />
  )
  const canCreateApproach = Boolean(!props.preview && state.viewer && live.repo.access.actor !== 'Public' &&
    live.repo.lifecycle_state === 'Ready' && request.state === 'Open' && request.change && request.permissions.can_read_change)
  const approaches = state.detail.links.alternatives.length > 0 && (
    <RequestApproaches
      canCreate={canCreateApproach}
      detail={state.detail}
      key={`approaches:${request.id}`}
      params={params}
      scope={scope}
    />
  )
  const stack = (
    <RequestStackContext
      key={request.id}
      detail={state.detail}
      params={params}
      childrenLoading={childrenLoading}
      childrenError={workspace?.childrenError}
      onLoadChildren={() => { void loadChildren() }}
    />
  )
  const conflicts = <RequestMainConflicts key={identity} request={request} />
  const ciApproval = sections.checks && matchingChecks && <RequestCiApproval controller={checks} detail={state.detail} key={`approval:${identity}`} />
  const ciNotice = sections.checks && !matchingChecks && <p className="text-xs text-warning-strong">No CI results for this head.</p>
  const publicNote = sections.checks && matchingChecks && requestPublicChecksNote(matchingChecks)
  const showChecks = sections.checks && matchingChecks && (
    request.mergeability.status !== 'Ready' || checks.error !== null || matchingChecks.can_approve ||
    requestChecksSummary(matchingChecks).status?.tone === 'danger'
  )

  return (
    <RequestAttachmentProvider
      actions={attachmentActions}
      live={live}
      requestId={request.id}
      viewerId={viewerId ?? 'anonymous'}
    >
      <Entrance>
        {requestActions.error || autoMerge.error ? (
          <p
            className="border-b border-border px-(--app-inset) py-2 text-sm text-danger-strong"
            role="alert"
          >
            {requestActions.error ?? autoMerge.error}
          </p>
        ) : null}
        <PresentationView
          focusedDiscussionId={props.focusedDiscussionId}
          key={props.preview ? request.change?.head_oid : undefined}
          request={request}
          params={params}
          showChecks={Boolean(showChecks)}
          notices={<>
            {conflicts}
            <ApproachFacts detail={state.detail} params={params} />
            {approaches}
            {stack}
            {ciNotice}
            {!props.preview && ciApproval}
            {publicNote && <p className="text-warning-strong">{publicNote}</p>}
          </>}
          presentation={props.presentation}
          preview={props.preview}
          slots={{
            title: <h1>{request.title}</h1>,
            author: actorHandle(state.detail.author),
            description: descriptionSection,
            status: <span className="inline-flex items-center gap-2"><RequestStateMark className="size-4" mark={requestStateMark(request)} />{requestMergeabilityLabel(request)}</span>,
            changes: sections.changes ? changesMenu : null,
            checks: sections.checks ? checksSection : null,
            discussion: children,
            merge: <RequestLifecycleActions {...lifecycle} mergeOnly />,
          }}
        >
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
                >
                  {activity.identity && <RequestActivityTimeline activity={activity} params={{ ...params, requestId: request.id }} />}
                  <RequestCreateDialog
                    alternativeTo={request.id}
                    disabled={!canCreateApproach}
                    hideTrigger={state.detail.links.alternatives.length > 0}
                    kind="draft"
                    params={params}
                    scope={scope}
                    view={request.view}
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
                </RequestDetailsMenu>
                {sections.changes ? changesMenu : null}
              </>
            }
            checks={matchingChecks}
            detail={state.detail}
            params={params}
            ownerInvitation={publicAsk !== null && isOwnerAsk(live.repo.owner_handle, publicAsk.origin, asker)}
            stateActions={
              <>
                {conflicts}
                {state.viewer && !request.mergeability.conflicts && (live.repo.access.actor === 'Public' || request.author_user_id === state.viewer.id) && (
                  <RequestContribution detail={state.detail} params={params} scope={scope} viewer={state.viewer.id} />
                )}
                {approaches}
                {stack}
                {ciNotice}
                {checksSection}
                {ciApproval}
                <RequestLifecycleActions {...lifecycle} />
              </>
            }
          />
          <RequestResolvedBy params={params} progress={sections.resolution} requests={state.detail.links.resolved_by} />
          <div className="min-w-0 pt-5">
            {descriptionSection}
            {publicAsk && <PublicAskActions cloneUrl={live.repo.git_remote_url} key={identity} params={params} request={request} />}
            <div className="min-w-0">{children}</div>
          </div>
        </PresentationView>
      </Entrance>
    </RequestAttachmentProvider>
  )
}

function RequestCiApproval({
  controller,
  detail,
}: {
  controller: RequestChecksController
  detail: RequestDetailResponse
}) {
  const [reviewed, setReviewed] = useState<{
    checks: RequestChecksResponse & { head_oid: string }
    author: RequestDetailResponse['author']
    authorRecord: RequestDetailResponse['author_record']
    diffStat: RequestDetailResponse['diff_stat']
  } | null>(null)
  const head = controller.checks.head_oid

  return (
    <>
      {controller.checks.can_approve && head ? (
        <Button
          disabled={controller.approving}
          onClick={() => setReviewed({
            checks: { ...controller.checks, head_oid: head },
            author: detail.author,
            authorRecord: detail.author_record,
            diffStat: detail.diff_stat,
          })}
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
          onConfirm={() => controller.approve(reviewed.checks.head_oid)}
          onOpenChange={(open) => { if (!open) setReviewed(null) }}
          open
          pending={controller.approving}
          title="Allow CI to run?"
        >
          <RequestCiApprovalFacts
            author={reviewed.author}
            authorRecord={reviewed.authorRecord}
            diffStat={reviewed.diffStat}
            error={controller.error}
            headOid={reviewed.checks.head_oid}
            triage={reviewed.checks}
          />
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
      className="mt-2 px-(--app-inset) py-2.5 text-xs leading-5"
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
