export function authReturnPath(value: unknown): string {
  if (typeof value !== 'string' || !value.startsWith('/')) return '/'
  const base = 'https://scope.invalid'
  const url = URL.parse(value, base)
  if (!url || url.origin !== base || url.pathname.startsWith('//') || /^\/sign-(in|up)(\/|$)/.test(url.pathname)) return '/'
  return url.pathname + url.search + url.hash
}

export function authDestination(path: string) {
  const pathname = path.split(/[?#]/, 1)[0] ?? '/'
  if (pathname === '/cli-login') return 'terminal authorization'
  if (pathname === '/settings') return 'account settings'
  if (pathname === '/github/setup') return 'the GitHub connection'
  if (pathname.startsWith('/invites/')) return 'your invitation'
  if (pathname.endsWith('/settings')) return 'repository settings'
  if (pathname.includes('/requests')) return 'the contribution request'
  if (pathname.split('/').length >= 3) return 'the repository'
  return 'your repositories'
}
