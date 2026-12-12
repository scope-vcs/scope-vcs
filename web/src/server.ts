import {
  createServerEntry,
  createStartHandler,
  defaultStreamHandler,
} from '@tanstack/react-start/server'

export default createServerEntry({
  fetch: ignoreCancelledRequests(createStartHandler(defaultStreamHandler)),
})

function ignoreCancelledRequests<Options>(
  fetch: (request: Request, options?: Options) => Promise<Response> | Response,
) {
  return async (request: Request, options?: Options) => {
    try {
      return await fetch(request, options)
    } catch (error) {
      if (request.signal.aborted) return new Response(null, { status: 499 })
      throw error
    }
  }
}
