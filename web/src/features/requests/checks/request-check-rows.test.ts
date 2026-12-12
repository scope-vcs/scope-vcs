import assert from 'node:assert/strict'
import test from 'node:test'
import type { RequestChecksResponse } from '../../../api/types.generated'
import { requestChecksSummary, requestFailedCheck } from './request-check-rows'

test('cancelled and stale jobs identify the merge blocker and preserve its reason', () => {
  for (const conclusion of ['cancelled', 'stale']) {
    const summary = requestChecksSummary({
      state: 'started',
      checks: [{ name: 'Build', status: 'completed', conclusion }],
    } as RequestChecksResponse)
    const failed = requestFailedCheck(summary)
    assert.equal(failed?.check.name, 'Build')
    assert.equal(failed.check.reason, conclusion)
  }
})
