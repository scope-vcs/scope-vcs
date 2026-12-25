export function signInTimes(cookieHeader: string) {
  const times = cookieHeader.split('; ')
    .filter((cookie) => cookie.startsWith('__client_uat') && !cookie.endsWith('=0'))
    .map((cookie) => cookie.slice(cookie.indexOf('=') + 1))
  return [...new Set(times)].sort().join()
}

export function drawnForScript(cookieHeader: string) {
  return `scopeDrawnFor(${JSON.stringify(signInTimes(cookieHeader)).replaceAll('<', '\\u003c')})`
}
