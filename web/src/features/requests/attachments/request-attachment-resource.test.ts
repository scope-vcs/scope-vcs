import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestAttachmentLimitsResponse, RequestAttachmentResponse } from '../../../api/types.generated'
import { requestAttachmentResource, requestAttachmentResourceIdentity, retainRetriedAttachment } from './request-attachment-resource'
import '../../../lib/page-state-test-fixtures'

const attachment = (state: RequestAttachmentResponse['state']) => ({ id: 'photo', state }) as RequestAttachmentResponse
const value = (state: RequestAttachmentResponse['state']) => ({
  attachments: [attachment(state)], limits: {} as RequestAttachmentLimitsResponse, mediaCacheKey: 'media',
})

test('a late retry answer cannot stop the refresh that shows the finished attachment', async () => {
  const identity = requestAttachmentResourceIdentity('scope', 'request')
  requestAttachmentResource.write(identity, value('Failed'))
  requestAttachmentResource.invalidate(identity)
  void requestAttachmentResource.ensure(identity, '', () => new Promise(() => {}))

  retainRetriedAttachment('scope', 'request', attachment('Processing'))
  assert.equal(requestAttachmentResource.peek(identity)?.attachments[0]?.state, 'Processing')
  const refreshed = await requestAttachmentResource.ensure(identity, '', async () => value('Ready'))
  assert.equal(refreshed?.attachments[0]?.state, 'Ready')
})
