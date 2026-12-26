export const DRAWN_THREADS_MAX = 25

export function reserveThreadHeights(list: HTMLElement, knownHeights: ReadonlyMap<string, number>) {
  const waiting = skippedThreads(list).filter((thread) => !thread.style.containIntrinsicSize)
  const unknown = waiting.filter((thread) => !knownHeights.has(thread.id))
  for (const thread of unknown) thread.style.contentVisibility = 'visible'
  const measured = new Map(unknown.map((thread) => [thread.id, contentHeight(thread)]))
  for (const thread of waiting) {
    thread.style.containIntrinsicSize = `auto 0px auto ${knownHeights.get(thread.id) ?? measured.get(thread.id)}px`
    thread.style.contentVisibility = ''
  }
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
