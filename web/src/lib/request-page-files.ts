import type { AnyRouter } from '@tanstack/react-router'
import type { FileRoutesById } from '../routeTree.gen'
import { perPage } from './page-state'

const REQUEST_PAGE_ROUTES = [
  '/$owner/$repo/requests/$requestId',
  '/$owner/$repo/requests/$requestId/_discussion',
  '/$owner/$repo/requests/$requestId/_discussion/',
] as const satisfies readonly (keyof FileRoutesById)[]

const waiting = perPage((): { files: string[] } => ({ files: [] }))

export function requestPageFiles(manifest: NonNullable<AnyRouter['ssr']>['manifest']) {
  const files = REQUEST_PAGE_ROUTES.flatMap((id) => {
    const { css = [], preloads = [] } = manifest?.routes[id] ?? {}
    return [...css, ...preloads].map((file) => typeof file === 'string' ? file : file.href)
  })
  return [...new Set(files)]
}

export function keepRequestPageFiles(files: string[]) {
  waiting().files = files
}

export function fetchRequestPageFiles() {
  for (const file of waiting().files.splice(0)) {
    void fetch(file, { priority: 'low' }).then((response) => response.blob()).catch(() => {})
  }
}
