import { layOutSkippedWhenIdle } from '@/lib/skipped-layout'

export const DRAWN_THREADS_MAX = 25

export function skipKnownThreadsUntilIdle(list: HTMLElement, knownHeights: ReadonlyMap<string, number>) {
  const waiting = skippedThreads(list).filter((thread) => thread.style.contentVisibility !== 'visible')
  for (const thread of waiting) {
    if (knownHeights.has(thread.id)) thread.style.containIntrinsicSize = `0px ${knownHeights.get(thread.id)}px`
    else thread.style.contentVisibility = 'visible'
  }
  return layOutSkippedWhenIdle(waiting.filter((thread) => knownHeights.has(thread.id)))
}

export function threadHeights(list: HTMLElement): ReadonlyMap<string, number> {
  return new Map(skippedThreads(list).map((thread) => [thread.id, contentHeight(thread)]))
}

function skippedThreads(list: HTMLElement) {
  return list.children.length > DRAWN_THREADS_MAX ? [...list.children] as HTMLElement[] : []
}

function contentHeight(thread: HTMLElement) {
  const { paddingBottom, paddingTop } = getComputedStyle(thread)
  return thread.getBoundingClientRect().height - Number.parseFloat(paddingTop) - Number.parseFloat(paddingBottom)
}
