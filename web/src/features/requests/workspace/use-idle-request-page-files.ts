import { useEffect } from 'react'
import { fetchRequestPageFiles } from '@/lib/request-page-files'
import { sessionReady, whenSessionReady } from '@/lib/viewer-state'
import { savesData, whenPageSettles } from '@/lib/when-idle'

const SIGN_IN_WAIT_MS = 60_000

export function useIdleRequestPageFiles(listSettled: boolean) {
  useEffect(() => {
    if (!listSettled || savesData()) return
    let left = false
    let stop: (() => void) | undefined
    void whenSessionReady(SIGN_IN_WAIT_MS).then(() => {
      if (!left && sessionReady()) stop = whenPageSettles(fetchRequestPageFiles)
    })
    return () => {
      left = true
      stop?.()
    }
  }, [listSettled])
}
