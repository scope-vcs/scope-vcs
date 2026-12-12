import { proxyAttachmentMedia } from '@/server/attachment-media-proxy'
import { createFileRoute } from '@tanstack/react-router'

type OriginalMedia = { params: { attachmentId: string; owner: string; repo: string; requestId: string }; request: Request }

const proxyOriginal = ({ params, request }: OriginalMedia) =>
  proxyAttachmentMedia(request, { ...params, kind: 'original' })

export const Route = createFileRoute(
  '/api/media/$owner/$repo/$requestId/$attachmentId/original',
)({
  server: { handlers: { GET: proxyOriginal, HEAD: proxyOriginal } },
})
