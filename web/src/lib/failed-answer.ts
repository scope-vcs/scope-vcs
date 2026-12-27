import { perPage } from './page-state'

export const FAILED_ANSWER_HEADER = 'x-scope-failed-answer'

const answer = perPage(() => ({ failed: false }))

export function markFailedAnswer() {
  answer().failed = true
}

export function answerFailed() {
  return answer().failed
}
