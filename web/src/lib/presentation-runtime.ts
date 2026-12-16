import { createIsomorphicFn } from '@tanstack/react-start'
import { presentationOrigin } from './presentation-origin'

export const readPresentationOrigin = createIsomorphicFn()
  .server(() => presentationOrigin(process.env.VITE_SCOPE_PRESENTATION_ORIGIN))
  .client(() => presentationOrigin(document.documentElement.dataset.presentationOrigin))
