import assert from 'node:assert/strict'
import test from 'node:test'
import {
  requestAttachmentDerivativeUrl,
  requestAttachmentOriginalUrl,
} from './request-attachment-media-url'

test('encodes path segments and partitions derivative URLs by media cache key', () => {
  const params = { owner: 'my org', repo: 'r/name', request_id: 'req#1' }
  assert.equal(
    requestAttachmentDerivativeUrl(params, 'att/1', 'der?1', 'key+1'),
    '/api/media/my%20org/r%2Fname/req%231/att%2F1/derivatives/der%3F1?k=key%2B1',
  )
  assert.equal(
    requestAttachmentOriginalUrl(params, 'att/1'),
    '/api/media/my%20org/r%2Fname/req%231/att%2F1/original',
  )
})
