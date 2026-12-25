import { readPreferenceCookie, savePreferenceCookie } from '@/lib/preference-cookie'

const COOKIE = 'scope-requests-sidebar'

export function readRequestWorkspaceCollapsed() {
  return readPreferenceCookie(COOKIE) === 'collapsed'
}

export function saveRequestWorkspaceCollapsed(collapsed: boolean) {
  savePreferenceCookie(COOKIE, collapsed ? 'collapsed' : 'pinned')
}
