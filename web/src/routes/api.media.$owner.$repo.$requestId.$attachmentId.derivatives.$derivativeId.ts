import { proxyAttachmentMedia } from '@/server/attachment-media-proxy'
import { createFileRoute } from '@tanstack/react-router'

export const Route = createFileRoute(
  '/api/media/$owner/$repo/$requestId/$attachmentId/derivatives/$derivativeId',
)({
  server: {
    handlers: {
      GET: ({ params, request }) => proxyAttachmentMedia(request, {
        attachmentId: params.attachmentId,
        derivativeId: params.derivativeId,
        kind: 'derivative',
        owner: params.owner,
        repo: params.repo,
        requestId: params.requestId,
      }),
      HEAD: ({ params, request }) => proxyAttachmentMedia(request, {
        attachmentId: params.attachmentId,
        derivativeId: params.derivativeId,
        kind: 'derivative',
        owner: params.owner,
        repo: params.repo,
        requestId: params.requestId,
      }),
    },
  },
})
