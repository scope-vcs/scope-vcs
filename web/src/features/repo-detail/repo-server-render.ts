import { endLoadsWithPage } from '@/lib/page-loads'
import { activateViewer } from '@/lib/viewer-state'
import { auth } from '@clerk/tanstack-react-start/server'
import { createIsomorphicFn } from '@tanstack/react-start'
import { getCookies, getRequest } from '@tanstack/react-start/server'

export const startRepoServerRender = createIsomorphicFn()
  .server(async () => {
    const chosen = process.env.SCOPE_RENDER_REPO_PAGES?.trim().toLowerCase()
    if (chosen && chosen !== 'server') return false
    const { userId } = await auth()
    if (userId === null && browserClaimsSession(getCookies())) return false
    activateViewer(userId)
    endLoadsWithPage(getRequest().signal)
    return true
  })
  .client(() => Promise.resolve(false))

function browserClaimsSession(cookies: Record<string, string | undefined>) {
  return Object.entries(cookies).some(([name, value]) => name.startsWith('__client_uat') && value !== undefined && value !== '0')
}
