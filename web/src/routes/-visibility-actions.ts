import { decisionInput, loadVisibilityForRequest, previewVisibilityForRequest, proposalInput, publishInput, saveVisibilityForRequest, visibilityInput } from '@/api/visibility-requests'
import { auth } from '@clerk/tanstack-react-start/server'
import { createServerFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'

async function checkViewer(expected: string) {
  if ((await auth()).userId !== expected) throw new Error('Your account changed. Reload before continuing.')
}

export const loadVisibility = createServerFn({ method: 'GET' })
  .validator(visibilityInput)
  .handler(async ({ data }) => {
    await checkViewer(data.viewerId)
    return loadVisibilityForRequest(data, getRequest().signal)
  })

export const proposeVisibility = createServerFn({ method: 'POST' })
  .validator(proposalInput)
  .handler(async ({ data }) => {
    await checkViewer(data.viewerId)
    return saveVisibilityForRequest(data)
  })

export const decideVisibility = createServerFn({ method: 'POST' })
  .validator(decisionInput)
  .handler(async ({ data }) => {
    await checkViewer(data.viewerId)
    return saveVisibilityForRequest(data)
  })

export const previewVisibility = createServerFn({ method: 'POST' })
  .validator(proposalInput)
  .handler(async ({ data }) => {
    await checkViewer(data.viewerId)
    return previewVisibilityForRequest(data)
  })

export const publishVisibility = createServerFn({ method: 'POST' })
  .validator(publishInput)
  .handler(async ({ data }) => {
    await checkViewer(data.viewerId)
    const opened = await saveVisibilityForRequest(data)
    if (!opened.request) return opened
    const request_id = opened.request.id
    const result = await saveVisibilityForRequest({ owner: data.owner, repo: data.repo, request_id, body: { approve: true } })
    return { ...result, request_id }
  })
