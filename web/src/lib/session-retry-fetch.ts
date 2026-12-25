import { SIGN_IN_REQUIRED_HEADER, SignInNotRenewedError } from '../api/sign-in-required'

export const SESSION_READY_BOUND_MS = 10_000
export const AUTH_STATUS_HEADER = 'x-clerk-auth-status'

type Session = {
  ready: () => boolean
  renew: () => Promise<string | null>
  viewerId: () => string | null | undefined
  whenReady: (boundMs: number) => Promise<void>
}

export function withSessionRetry(send: typeof fetch, session: Session): typeof fetch {
  return async (input, init) => {
    const readyAtSend = session.ready()
    const viewerId = session.viewerId()
    const samePerson = () => !viewerId || session.viewerId() === viewerId
    const reads = (init?.method ?? 'GET') === 'GET'
    const unrecognized = ({ headers }: Response) => headers.has(SIGN_IN_REQUIRED_HEADER)
      || (reads && Boolean(viewerId) && headers.get(AUTH_STATUS_HEADER) === 'signed-out')
    let response = await send(input, init)
    if (!unrecognized(response) || (readyAtSend && !viewerId)) return response
    const usable = readyAtSend ? await renewed(session) : await session.whenReady(SESSION_READY_BOUND_MS).then(() => true)
    if (usable && samePerson()) {
      await response.body?.cancel()
      response = await send(input, init)
    }
    if (!viewerId || !samePerson() || !unrecognized(response)) return response
    await response.body?.cancel()
    throw new SignInNotRenewedError()
  }
}

function renewed(session: Session) {
  return new Promise<boolean>((resolve) => {
    const timer = setTimeout(resolve, SESSION_READY_BOUND_MS, false)
    void session.renew().then(Boolean, () => false).then((usable) => {
      clearTimeout(timer)
      resolve(usable)
    })
  })
}
