import type { RequestRatingsResponse } from '../../../api/types.generated'
import { affectsRequestKey, createRepoResource } from '../../repo-detail/repo-resource'

export const requestRatingsResource = createRepoResource<RequestRatingsResponse>({
  name: 'requestRatings',
  invalidatedBy: ['requestTimeline', 'requestDiscussion'],
  affectedBy: affectsRequestKey,
  maxEntries: 16,
})
