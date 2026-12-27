import { useEffect } from 'react'
import type { RepoLiveState } from '../../api/types'
import { runWhilePageVisible } from '../../lib/page-visibility'
import { abortableDelay, reconnectDelay } from './repo-event-stream'
import { isRetryableRepoError } from './repo-resource-fetch'
import { loadRepoSummary } from './repo-summary-resource'

const RECONNECT_ATTEMPTS_WAITED = [0, 3] as const

export function useRepoReturn({ error, identity, load, onAnswer }: {
  error: unknown
  identity: string
  load: (signal: AbortSignal) => Promise<RepoLiveState>
  onAnswer: () => void
}) {
  useEffect(() => {
    if (!isRetryableRepoError(error)) return
    return runWhilePageVisible(() => {
      const controller = new AbortController()
      const read = () => loadRepoSummary(identity, (signal) => load(AbortSignal.any([controller.signal, signal])))
      void readUntilAnswered({ onAnswer, read, signal: controller.signal })
      return () => controller.abort()
    }, { restartOnOnline: true })
  }, [error, identity, load, onAnswer])
}

export async function readUntilAnswered({ onAnswer, random = Math.random, read, signal, wait = abortableDelay }: {
  onAnswer: () => void
  random?: () => number
  read: () => Promise<unknown>
  signal: AbortSignal
  wait?: (milliseconds: number, signal: AbortSignal) => Promise<void>
}) {
  const left = () => signal.aborted
  for (const attempt of RECONNECT_ATTEMPTS_WAITED) {
    await wait(reconnectDelay(attempt, random()), signal)
    if (left()) return
    const error: unknown = await read().then(() => null, (reason: unknown) => reason)
    if (left()) return
    if (isRetryableRepoError(error)) continue
    onAnswer()
    return
  }
}
