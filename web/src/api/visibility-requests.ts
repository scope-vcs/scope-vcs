import { createApiClient } from './client'
import { HttpError } from './http'
import { id, object, optionalId, parseRepoParams, validated } from './input-primitives'
import { apiPath } from './paths'
import type { RepoParams } from './types'
import { ApiRouteTemplates, type CreateVisibilityRequest, type DecideVisibilityRequest } from './types.generated'
import {
  CreateVisibilityRequestValidator,
  DecideVisibilityRequestValidator,
  RepoConfigResponseValidator,
  VisibilityPreviewValidator,
  VisibilityRequestListResponseValidator,
  VisibilityRequestResponseValidator,
} from './validators.generated'

function viewer(input: unknown) {
  return { ...parseRepoParams(input), viewerId: id(object(input).viewerId, 'Viewer') }
}

export function visibilityInput(input: unknown) {
  const { id, before } = object(input)
  return { ...viewer(input), id: optionalId(id, 'Visibility request'), before: optionalId(before, 'Page') }
}

export function proposalInput(input: unknown) {
  return { ...viewer(input), body: validated('visibility request', CreateVisibilityRequestValidator, object(input).body) }
}

export function decisionInput(input: unknown) {
  const { body, request_id } = object(input)
  return {
    ...viewer(input), request_id: id(request_id, 'Visibility request'),
    body: validated('visibility decision', DecideVisibilityRequestValidator, body),
  }
}

export async function loadVisibilityForRequest(params: RepoParams & { id?: string; before?: string }, signal: AbortSignal) {
  const api = createApiClient()
  const [config, list] = await Promise.all([
    api.get(apiPath(ApiRouteTemplates.repoConfig, params), RepoConfigResponseValidator, { auth: 'required', signal }),
    api.get(apiPath(ApiRouteTemplates.repoVisibilityRequests, params, { id: params.id, before: params.before }), VisibilityRequestListResponseValidator, { auth: 'required', signal }),
  ])
  return { config, ...list }
}

export async function previewVisibilityForRequest(input: RepoParams & { body: CreateVisibilityRequest }) {
  try {
    const preview = await createApiClient().post(
      apiPath(ApiRouteTemplates.repoVisibilityPreview, input), VisibilityPreviewValidator, { auth: 'required', body: input.body },
    )
    return { preview }
  } catch (error) {
    if (error instanceof HttpError && [400, 403, 409, 422].includes(error.status)) return { error: error.message }
    throw error
  }
}

export function publishInput(input: unknown) {
  return { ...proposalInput(input), expected: id(object(input).expected, 'Preview') }
}

export async function saveVisibilityForRequest(input: RepoParams & (
  { body: CreateVisibilityRequest; expected?: string } | { request_id: string; body: DecideVisibilityRequest }
)) {
  const route = 'request_id' in input ? ApiRouteTemplates.repoVisibilityDecision : ApiRouteTemplates.repoVisibilityRequests
  try {
    const request = await createApiClient().post(
      apiPath(route, input, { expected_preview: 'expected' in input ? input.expected : undefined }), VisibilityRequestResponseValidator, { auth: 'required', body: input.body },
    )
    return { request }
  } catch (error) {
    if (error instanceof HttpError && [400, 403, 409, 422].includes(error.status)) return { error: error.message }
    throw error
  }
}
