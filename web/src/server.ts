import { createServerEntry, createStartHandler, defaultStreamHandler } from '@tanstack/react-start/server'
import { ignoreCancelledRequests } from './server/cancelled-requests'

export default createServerEntry({
  fetch: ignoreCancelledRequests(createStartHandler(defaultStreamHandler)),
})
