import { TemporaryFailureError } from '../../../api/temporary-failure'
import type { RequestChildrenPageResponse, RequestDetailResponse, RequestStateResponse } from '../../../api/types.generated'
import { createRepoResource, repoResourceKey } from '../../repo-detail/repo-resource'
import { replaceEqualDeep } from '../../../lib/structural-sharing'
import { resourceErrorMessage } from '../../../lib/use-cached-resource'
import type { VersionedPresentation } from '../presentation/presentation-reply'

export type RequestStateValue = { presentation?: VersionedPresentation | null; state: RequestStateResponse | null; childrenPages?: number; childrenError?: string | null }
type LoadRequestState = (signal: AbortSignal, heldPresentationVersion?: number) => Promise<RequestStateValue>

export const requestStateResource = createRepoResource<RequestStateValue>({
  name: 'requestState',
  invalidatedBy: ['request', 'requestTimeline', 'requestDiscussion', 'checks'],
  coalesceOnChange: (changes, [id]) => !changes.some(change => change.topic === 'request' && change.requestId === id),
  affectedBy: ({ requestId, topic, workflowRunsOnly }, key, { snapshot }) => {
    if (workflowRunsOnly && !snapshot.pending) {
      return Boolean(snapshot.value?.state?.checks.checks.some(check => check.status !== null))
    }
    if (requestId === undefined || key[0] === requestId) return true
    if (topic === 'requestDiscussion') return false
    if (snapshot.pending) return true
    const detail = snapshot.value?.state?.detail
    return Boolean(detail && requestsShownWith(detail).some((shown) => shown?.id === requestId))
  },
  maxEntries: 16,
  maxWeight: 2 * 1024 * 1024,
  weightOf: value => JSON.stringify(value).length * 2,
})

function requestsShownWith({ links, stack_navigation: navigation }: RequestDetailResponse) {
  return [
    ...navigation.ancestors,
    ...navigation.children.requests,
    ...links.resolves,
    ...links.resolved_by,
    ...links.alternatives,
    ...links.derived_from.map(source => source.request),
    links.close_named,
  ]
}

export function requestStateIdentity(scope: string, requestId: string) {
  return repoResourceKey(scope, requestId)
}

export async function loadRequestStateValue(
  identity: string,
  load: LoadRequestState,
  loadChildren?: (cursor: string, signal: AbortSignal) => Promise<RequestChildrenPageResponse>,
) {
  try {
    return await requestStateResource.load(identity, '', (signal) => reloadRequestStateValue(identity, load, loadChildren, signal))
  } catch (error) {
    const { value, version, pending, stale } = requestStateResource.getSnapshot(identity)
    if (value) return value
    if (version !== null && (pending || stale || error instanceof TemporaryFailureError)) return null
    throw error
  }
}

export async function loadStackChild(
  identity: string,
  stillHere: () => boolean,
  load: (signal: AbortSignal) => Promise<RequestStateValue>,
) {
  while (stillHere()) {
    const value = await requestStateResource.ensure(identity, '', load)
    if (value) return value.state?.detail.request
    const { error, version } = requestStateResource.getSnapshot(identity)
    if (error !== null) throw error instanceof Error ? error : new Error('Could not load the next request.', { cause: error })
    if (version === null) break
  }
  return undefined
}

export async function reloadRequestStateValue(identity: string, load: LoadRequestState, loadChildren: ((cursor: string, signal: AbortSignal) => Promise<RequestChildrenPageResponse>) | undefined, signal: AbortSignal) {
  const previous = requestStateResource.peek(identity)
  const pages = previous?.childrenPages ?? 1
  let value: RequestStateValue = { ...await load(signal, previous?.presentation?.version), childrenPages: 1, childrenError: null }
  const revision = value.state?.auto_merge.revision_id
  if (value.presentation === undefined && revision && previous?.state?.auto_merge.revision_id === revision) {
    value.presentation = previous.presentation
  }
  for (let page = 1; page < pages && loadChildren; page++) {
    const cursor = value.state?.detail.stack_navigation.children.next_cursor
    if (!cursor) break
    try {
      value = appendChildren(value, await loadChildren(cursor, signal))
    } catch (error) {
      if (signal.aborted) throw error
      return { ...value, childrenError: resourceErrorMessage(error, 'Children are unavailable.') }
    }
  }
  return replaceEqualDeep(previous, value)
}

export async function loadMoreRequestChildren(identity: string, load: (cursor: string, signal: AbortSignal) => Promise<RequestChildrenPageResponse>) {
  const snapshot = requestStateResource.getSnapshot(identity)
  const value = snapshot.value
  const cursor = value?.state?.detail.stack_navigation.children.next_cursor
  if (!value || !cursor || snapshot.stale || snapshot.pending) return
  try {
    const children = await load(cursor, new AbortController().signal)
    requestStateResource.writeIfUnchanged(identity, snapshot, appendChildren(value, children))
  } catch (error) {
    requestStateResource.writeIfUnchanged(identity, snapshot, { ...value, childrenError: resourceErrorMessage(error, 'Children are unavailable.') })
  }
}

function appendChildren(value: RequestStateValue, page: RequestChildrenPageResponse): RequestStateValue {
  if (!value.state) return value
  const { detail } = value.state
  const navigation = detail.stack_navigation
  const requests = new Map(navigation.children.requests.map((node) => [node.id, node]))
  for (const node of page.requests) requests.set(node.id, node)
  return {
    ...value,
    childrenPages: (value.childrenPages ?? 1) + 1,
    childrenError: null,
    state: { ...value.state, detail: { ...detail, stack_navigation: { ...navigation, children: { requests: [...requests.values()], next_cursor: page.next_cursor } } } },
  }
}

export function currentRequestChecks({ detail: { request }, checks }: RequestStateResponse) {
  const head = request.change?.head_oid
  return head && checks.request_id === request.id && checks.head_oid === head ? checks : null
}

export function reconcileRequestState(
  identity: string,
  snapshot: ReturnType<typeof requestStateResource.getSnapshot>,
  update: (state: RequestStateResponse) => RequestStateResponse,
) {
  const state = snapshot.value?.state
  if (!state) return false
  const next = update(state)
  const requestId = state.detail.request.id
  const head = state.detail.request.change?.head_oid ?? null
  if (next.detail.request.id !== requestId || next.checks.request_id !== requestId || next.auto_merge.request_id !== requestId) return false
  if ((next.detail.request.change?.head_oid ?? null) !== head || next.checks.head_oid !== head || next.auto_merge.head_oid !== head) return false
  return requestStateResource.writeIfUnchanged(identity, snapshot, { ...snapshot.value, state: next })
}
