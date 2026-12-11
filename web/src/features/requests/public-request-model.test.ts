import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestBacklogItemResponse } from '../../api/types.generated'
import { featuredAsk } from './public-request-model'

test('a public report cannot be presented as the owner’s invitation', () => {
  const owner = { id: 'owner', handle: 'dev' }
  const invitation = { origin: { kind: 'native' }, asker: { kind: 'user', user: owner }, worker: null } as RequestBacklogItemResponse
  const reports: RequestBacklogItemResponse[] = [
    { ...invitation, asker: null },
    { ...invitation, asker: { kind: 'user', user: { id: 'reader', handle: 'visitor' } } },
    { ...invitation, origin: { kind: 'github_issue', github_issue_number: 1, source_url: 'https://example.com/1' } },
  ]
  assert.equal(featuredAsk('dev', reports), undefined)
  assert.equal(featuredAsk('dev', [...reports, invitation]), invitation)
})
