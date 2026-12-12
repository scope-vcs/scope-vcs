import { proxyAttachmentMedia } from '@/server/attachment-media-proxy'
import { createFileRoute } from '@tanstack/react-router'

type DerivativeMedia = {
  params: { attachmentId: string; derivativeId: string; owner: string; repo: string; requestId: string }
  request: Request
}

const proxyDerivative = ({ params, request }: DerivativeMedia) =>
  proxyAttachmentMedia(request, { ...params, kind: 'derivative' })

export const Route = createFileRoute(
  '/api/media/$owner/$repo/$requestId/$attachmentId/derivatives/$derivativeId',
)({
  server: { handlers: { GET: proxyDerivative, HEAD: proxyDerivative } },
})
