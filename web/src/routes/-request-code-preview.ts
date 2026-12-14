import { createApiClient } from '@/api/client'
import { apiPath } from '@/api/paths'
import { parseLoadRequestRevisionDiffInput, parseLoadRequestRevisionsInput } from '@/api/request-inputs'
import { loadRequestRevisionsForRequest } from '@/api/requests'
import { ApiRouteTemplates } from '@/api/types.generated'
import { ReviewFileDiffResponseValidator } from '@/api/validators.generated'
import { requestPreviewLines } from '@/features/requests/detail/request-code-preview-model'
import { displayRouteFilePath } from '@/lib/route-file'
import { auth } from '@clerk/tanstack-react-start/server'
import { createServerFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'

export const loadPreviewRevisions = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestRevisionsInput)
  .handler(async ({ data }) => {
    const [{ userId }, revisions] = await Promise.all([auth(), loadRequestRevisionsForRequest(data)])
    return { viewerId: userId, revisions }
  })

export const loadPreviewLines = createServerFn({ method: 'GET' })
  .validator(parseLoadRequestRevisionDiffInput)
  .handler(async ({ data }) => {
    const path = apiPath(ApiRouteTemplates.repoRequestRevisionFileDiff, data, {
      comparison: 'request', path: data.path, format: 'hunks',
    })
    const [{ userId }, diff] = await Promise.all([
      auth(),
      createApiClient().get(path, ReviewFileDiffResponseValidator, { auth: 'optional', signal: getRequest().signal }),
    ])
    if (displayRouteFilePath(diff.path) !== displayRouteFilePath(data.path)) throw new Error('File changed.')
    return { viewerId: userId, lines: requestPreviewLines(diff.patch?.unified ?? '') }
  })
