import { servePagesFor } from './lib/page-state'
import { getRequest } from '@tanstack/react-start/server'
import {
  createServerEntry,
  createStartHandler,
  defaultStreamHandler,
} from '@tanstack/react-start/server'
import clientImportMap from 'virtual:client-import-map'
import { withImportMap } from './server/import-map'

servePagesFor(getRequest)

export default createServerEntry({
  fetch: ignoreCancelledRequests(withImportMap(createStartHandler(defaultStreamHandler), clientImportMap)),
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
