import { StartClient } from '@tanstack/react-start/client'
import { hydrateRoot } from 'react-dom/client'
import { reportFrontendError } from './analytics/diagnostics'
import { reloadOncePerBuildForMissingAssets } from './lib/missing-assets'

reloadOncePerBuildForMissingAssets()

hydrateRoot(document, <StartClient />, {
  onRecoverableError: (error) => reportFrontendError(error, 'hydration'),
})
