import { useAuth } from '@clerk/tanstack-react-start'
import { useCallback, useEffect } from 'react'
import type { RepoSummaryResponse, ThemeResponse } from '@/api/types.generated'
import { useCachedResource } from '@/lib/use-cached-resource'
import { loadTheme } from '@/routes/-theme-actions'
import { themeResource as resource } from '../repo-detail/repo-appearance-resources'
import { repoResourceKey } from '../repo-detail/repo-resource'
import { fetchRepoResource } from '../repo-detail/repo-resource-fetch'
import { repoResourceScope } from '../repo-detail/repo-resource-scope'
import { parseTheme, type Target } from './theme'

const ACCOUNT_THEME_FRESH_MS = 60_000

function themeValue(response: ThemeResponse, target: Target) {
  return { ...response, loadedAt: Date.now(), layer: response.theme ? parseTheme(response.theme, target) : undefined }
}

function useLayer(target: Target, repo?: RepoSummaryResponse) {
  const { userId, isLoaded } = useAuth()
  const owner = repo?.owner_handle
  const name = repo?.name
  const identity = !isLoaded ? null : target === 'account'
    ? userId ? 'appearance:' + userId : null
    : repo && (userId || target === 'repository') ? repoResourceKey(repoResourceScope(repo, userId ?? null), target) : null
  useEffect(() => {
    if (!identity) return
    const refresh = () => {
      const { value, error, pending } = resource.getSnapshot(identity)
      const expired = target === 'account' && value && Date.now() - value.loadedAt >= ACCOUNT_THEME_FRESH_MS
      if (!pending && (error !== null || expired)) resource.invalidate(identity)
    }
    refresh()
    const channel = target === 'account' && typeof BroadcastChannel !== 'undefined'
      ? new BroadcastChannel(identity) : null
    if (channel) channel.onmessage = ({ data }) => {
      if (data > (resource.peek(identity)?.version ?? -1)) resource.invalidate(identity)
    }
    window.addEventListener('focus', refresh)
    window.addEventListener('online', refresh)
    return () => {
      channel?.close()
      window.removeEventListener('focus', refresh)
      window.removeEventListener('online', refresh)
    }
  }, [identity, target])
  return useCachedResource({
    resource, identity, fallbackError: 'Theme unavailable.',
    load: useCallback(async (signal: AbortSignal) => {
      const result = await loadTheme({ data: { owner, repo: name, target }, signal, fetch: fetchRepoResource })
      if (!result) throw new Error('Theme unavailable.')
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
      if (!identity) return
      resource.write(identity, themeValue(value, target))
      if (target === 'account' && typeof BroadcastChannel !== 'undefined') {
        const channel = new BroadcastChannel(identity)
        channel.postMessage(value.version)
        channel.close()
      }
    },
  }
}
