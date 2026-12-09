import type { RequestParams } from '@/api/types'

export function requestAttachmentDerivativeUrl(
  params: RequestParams,
  attachmentId: string,
  derivativeId: string,
  mediaCacheKey: string,
) {
  return `${attachmentMediaBase(params, attachmentId)}/derivatives/${encodeURIComponent(derivativeId)}?k=${encodeURIComponent(mediaCacheKey)}`
}

export function requestAttachmentOriginalUrl(
  params: RequestParams,
  attachmentId: string,
) {
  return `${attachmentMediaBase(params, attachmentId)}/original`
}

function attachmentMediaBase(params: RequestParams, attachmentId: string) {
  return [
    '/api/media',
    encodeURIComponent(params.owner),
    encodeURIComponent(params.repo),
    encodeURIComponent(params.request_id),
    encodeURIComponent(attachmentId),
  ].join('/')
}
