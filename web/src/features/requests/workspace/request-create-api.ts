import { createApiClient } from '@/api/client'
import { id, object, optionalId, parseRepoViewInput, text } from '@/api/input-primitives'
import { apiPath } from '@/api/paths'
import { ApiRouteTemplates, type CreateRequestAskRequest, type StartRequestRequest } from '@/api/types.generated'
import { RequestMutationResponseValidator } from '@/api/validators.generated'

export function parseCreateRequest(input: unknown) {
  const data = object(input)
  const base = { ...parseRepoViewInput(data), title: text(data.title, 'Title', 256).trim() }
  if (data.kind === 'ask') {
    return { ...base, kind: data.kind, body: text(data.body, 'Ask', 256 * 1024) } as const
  }
  if (data.kind === 'draft') {
    return { ...base, kind: data.kind, name: id(data.name, 'Branch'), resolves: optionalId(data.resolves, 'Ask') } as const
  }
  throw new Error('Choose an ask or a draft.')
}

export function createRequestForRequest(input: ReturnType<typeof parseCreateRequest>) {
  const { title, view } = input
  const body: CreateRequestAskRequest | StartRequestRequest = input.kind === 'ask'
    ? { title, view, text_markdown: input.body }
    : { title, view, name: input.name, base: null, resolves: input.resolves ? [input.resolves] : [] }
  const path = input.kind === 'ask' ? ApiRouteTemplates.repoRequestAsks : ApiRouteTemplates.repoRequests
  return createApiClient().post(apiPath(path, input), RequestMutationResponseValidator, { auth: 'required', body })
}
