import { perPage } from './page-state'

const pageLoads = perPage((): { ending: AbortController | null } => ({ ending: null }))

export function endLoadsWithPage(abandoned: AbortSignal) {
  const ending = new AbortController()
  pageLoads().ending = ending
  abandoned.addEventListener('abort', () => ending.abort(), { once: true })
}

export function endPageLoads() {
  pageLoads().ending?.abort()
}

export function untilPageEnds(signal: AbortSignal | undefined) {
  const ending = pageLoads().ending?.signal
  return ending && signal ? AbortSignal.any([ending, signal]) : ending ?? signal
}
