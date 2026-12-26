import type { RepoParams } from '@/api/types'
import { useAuth } from '@clerk/tanstack-react-start'
import { useRouter } from '@tanstack/react-router'
import { useEffect, useEffectEvent } from 'react'
import { preloadRepoHome } from './repo-home-data'
import { useRepoLayout, useRepoScope } from './repo-layout-context'
import { preloadShownRepoFileList } from './use-repo-code-resources'
import { useViewingAs } from './use-viewing-as'

export function useIdleRepoFileList({ params, preview }: { params: RepoParams; preview: boolean }) {
  const live = useRepoLayout()
  const scope = useRepoScope(live.repo)
  const { userId } = useAuth()
  const { view } = useViewingAs()
  const router = useRouter()
  const settleHome = useEffectEvent(async () => {
    if (scope) await preloadRepoHome(params, { live, scope, view, viewerId: userId ?? null }, { preview, readmeOpen: Boolean(window.location.hash) })
  })
  const loadFileList = useEffectEvent(() => scope ? preloadShownRepoFileList({ params, repo: live.repo, scope, view }) : undefined)
  useEffect(() => {
    if (!scope || savesData()) return
    let left = false
    let stopLoading: (() => void) | undefined
    void settleHome().then(() => whenIdle(() => {
      if (!left) stopLoading = loadFileList()
    }))
    const unsubscribe = router.subscribe('onBeforeNavigate', ({ pathChanged, toLocation }) => {
      if (!pathChanged || toLocation.pathname.endsWith('/code')) return
      left = true
      stopLoading?.()
    })
    return () => {
      left = true
      unsubscribe()
    }
  }, [router, scope, view])
}

function savesData() {
  return (navigator as Navigator & { connection?: { saveData?: boolean } }).connection?.saveData === true
}

function whenIdle(run: () => void) {
  if (typeof window.requestIdleCallback === 'function') window.requestIdleCallback(run)
  else setTimeout(run)
}
