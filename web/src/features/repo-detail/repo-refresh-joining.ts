import type { RepoChangeEvent } from '../../api/types.generated'
import type { RepoChange } from './repo-resource'

const JOINING_WAITS_MS = [1_000, 2_000, 3_000] as const

const isAboutOneRequest = (kind: RepoChangeEvent['kind']) => typeof kind === 'object'
  && ('RequestStateChanged' in kind || 'RequestTimelineChanged' in kind || 'RequestAttachmentChanged' in kind)
const coversEveryRequest = ({ topic }: RepoChange) => topic === 'summary' || topic === 'requestList'

export function joinRequestRefreshes(refresh: (changes: RepoChange[]) => void) {
  const waiting = new Map<RepoChange['topic'], RepoChange>()
  let timer: ReturnType<typeof setTimeout> | undefined
  let joined = 0

  const refreshThenWait = (changes: RepoChange[]) => {
    const everything = [...waiting.values(), ...changes]
    waiting.clear()
    clearTimeout(timer)
    timer = setTimeout(onWaited, JOINING_WAITS_MS[Math.min(joined, JOINING_WAITS_MS.length - 1)])
    refresh(everything)
  }
  const onWaited = () => {
    timer = undefined
    joined = waiting.size > 0 ? joined + 1 : 0
    if (waiting.size > 0) refreshThenWait([])
  }

  return {
    onEvent({ kind }: RepoChangeEvent, changes: RepoChange[]) {
      if (!changes.some(coversEveryRequest)) return refresh(changes)
      if (!isAboutOneRequest(kind) || timer === undefined) return refreshThenWait(changes)
      for (const change of changes.filter(coversEveryRequest)) waiting.set(change.topic, change)
      const immediate = changes.filter((change) => !coversEveryRequest(change))
      if (immediate.length > 0) refresh(immediate)
    },
    stop() {
      clearTimeout(timer)
      timer = undefined
      joined = 0
      if (waiting.size > 0) refresh([...waiting.values()])
      waiting.clear()
    },
  }
}
