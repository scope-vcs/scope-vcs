import { discardOnRefreshError } from './repo-resource-fetch'
import { loadVisibility } from '@/routes/-visibility-actions'
import { createRepoResource, repoResourceKey } from './repo-resource'

export const visibilityResource = createRepoResource<Awaited<ReturnType<typeof loadVisibility>>>({
  name: 'visibilityRequests',
  invalidatedBy: ['repository'],
  dropsValueOn: discardOnRefreshError,
  maxWeight: 4 * 1024 * 1024,
  weightOf: value => JSON.stringify(value).length * 2,
})

export function visibilityIdentity(scope: string, selected?: string, before?: string) {
  return repoResourceKey(scope, selected ?? ('list:' + (before ?? '')))
}
