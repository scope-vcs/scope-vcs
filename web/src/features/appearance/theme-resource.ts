import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback } from 'react'
import type { RepoSummaryResponse, ThemeResponse } from '@/api/types.generated'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadTheme } from '@/routes/-theme-actions'
import { createRepoResource, repoResourceKey } from '../repo-detail/repo-resource'
import { repoResourceScope } from '../repo-detail/repo-resource-scope'
import { parseTheme, type Target } from './theme'

function themeValue(response: ThemeResponse, target: Target) {
  return { ...response, layer: response.theme ? parseTheme(response.theme, target) : undefined }
}

const resource = createRepoResource<ReturnType<typeof themeValue>>({
  invalidatedBy: ['repository'], maxEntries: 0, dropsValueOn: () => true,
})

function useLayer(target: Target, repo?: RepoSummaryResponse) {
  const { userId, isLoaded } = useAuth()
  const owner = repo?.owner_handle
  const name = repo?.name
  const identity = !isLoaded ? null : target === 'account'
    ? userId ? 'appearance:' + userId : null
    : repo && (userId || target === 'repository') ? repoResourceKey(repoResourceScope(repo, userId ?? null), target) : null
  return useCachedResource({
    resource, identity, fallbackError: 'Theme unavailable.',
    load: useCallback(async (signal: AbortSignal) => {
      const result = await loadTheme({ data: { owner, repo: name, target }, signal })
      return themeValue(result, target)
    }, [target, owner, name]),
  })
}

export function useLayers(repo?: RepoSummaryResponse) {
  const account = useLayer('account')
  const repository = useLayer('repository', repo)
  const personal = useLayer('personal', repo)
  const states = { account, repository, personal }
  const layers = {
    account: account.value?.layer,
    repository: account.status === 'idle' || account.status === 'loaded' ? repository.value?.layer : undefined,
    personal: personal.value?.layer,
  }
  return {
    states, layers,
    saved(target: Target, value: ThemeResponse) {
      const identity = states[target].identity
      if (identity) resource.write(identity, themeValue(value, target))
    },
  }
}
