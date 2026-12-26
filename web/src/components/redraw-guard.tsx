import { drawnForScript } from '@/lib/sign-in-times'
import { ScriptOnce } from '@tanstack/react-router'
import { createIsomorphicFn } from '@tanstack/react-start'
import { getRequest } from '@tanstack/react-start/server'

const drawnForThisRequest = createIsomorphicFn()
  .server(() => drawnForScript(getRequest().headers.get('cookie') ?? ''))
  .client(() => '')

export function PersonGuard() {
  return <ScriptOnce>{drawnForThisRequest()}</ScriptOnce>
}

export function RedrawGuard() {
  return <ScriptOnce>scopeDrawnOnce()</ScriptOnce>
}
