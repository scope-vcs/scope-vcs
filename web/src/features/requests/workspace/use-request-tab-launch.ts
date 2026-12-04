import { useRouter } from '@tanstack/react-router'
import { useEffect } from 'react'
import { queueRequestTabLaunch } from './request-tab-store'

type LaunchParams = { targetURL?: string | null }
type LaunchQueue = { setConsumer: (consumer: (params: LaunchParams) => void) => void }

export function useRequestTabLaunch() {
  const router = useRouter()
  useEffect(() => {
    const { launchQueue } = window as Window & { launchQueue?: LaunchQueue }
    launchQueue?.setConsumer(({ targetURL }) => {
      if (!targetURL) return
      let url: URL
      try {
        url = new URL(targetURL, window.location.origin)
      } catch {
        return
      }
      if (url.origin !== window.location.origin) return
      queueRequestTabLaunch(url.pathname)
      void router.navigate({ href: `${url.pathname}${url.search}${url.hash}` })
    })
  }, [router])
}
