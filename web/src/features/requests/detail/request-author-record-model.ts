import type { RequestAuthorRecordResponse } from '../../../api/types.generated'

export function authorRecordSummary(record: RequestAuthorRecordResponse) {
  if (record.kind === 'first_request') return 'First request in this repository'
  const { rating } = record
  return [
    record.merged && `${record.merged} merged`,
    record.closed && `${record.closed} closed`,
    record.withdrawn && `${record.withdrawn} withdrawn`,
    record.other_open && `${record.other_open} other open`,
    rating && rating.count > 0
      ? `Rated ${(rating.score_sum / rating.count).toFixed(1)} from ${rating.count} ${rating.count === 1 ? 'rating' : 'ratings'}`
      : 'Not rated yet',
  ].filter(Boolean).join(' · ')
}
