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
    const sources = data.derived_from ?? []
    if (!Array.isArray(sources)) throw new Error('Choose the source revisions.')
    return {
      ...base, kind: data.kind, name: id(data.name, 'Branch'), resolves: optionalId(data.resolves, 'Ask'),
      alternative_to: optionalId(data.alternative_to, 'Alternative'),
      description_markdown: text(data.body ?? '', 'Description', 256 * 1024, true),
      derived_from: sources.map((value: unknown) => {
        const source = object(value)
        return { request_id: id(source.request_id, 'Request'), revision_id: id(source.revision_id, 'Revision') }
      }),
    } as const
  }
  throw new Error('Choose an ask or a draft.')
}

export function createRequestForRequest(input: ReturnType<typeof parseCreateRequest>) {
  const { title, view } = input
  const body: CreateRequestAskRequest | StartRequestRequest = input.kind === 'ask'
    ? { title, view, text_markdown: input.body }
    : {
        title, view, name: input.name, base: null, resolves: input.resolves ? [input.resolves] : [],
        alternative_to: input.alternative_to ?? null,
        derived_from: input.derived_from,
        description_markdown: input.description_markdown || null,
      }
  const path = input.kind === 'ask' ? ApiRouteTemplates.repoRequestAsks : ApiRouteTemplates.repoRequests
  return createApiClient().post(apiPath(path, input), RequestMutationResponseValidator, { auth: 'required', body })
}
