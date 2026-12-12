import { createApiClient } from '@/api/client'
import { loadCliInstallStateForRequest } from '@/api/cli-install'
import type { ProfileState } from './types'
import { apiPath } from './paths'
import { ApiRouteTemplates } from './types.generated'
import {
  AccountSessionResponseValidator,
  OwnerProfileResponseValidator,
} from './validators.generated'

export async function loadOwnerProfileForRequest(
  handle: string,
): Promise<ProfileState> {
  const api = createApiClient()
  const [account, profile, cliInstall] = await Promise.all([
    api.get(ApiRouteTemplates.accountSession, AccountSessionResponseValidator, { auth: 'optional' }),
    api.get(
      apiPath('ownerRepositories', { handle }),
      OwnerProfileResponseValidator,
      { auth: 'optional' },
    ),
    loadCliInstallStateForRequest(),
  ])

  return { ...cliInstall, account, profile }
}

export async function loadAuthenticatedAccountForRequest() {
  const api = createApiClient()
  return api.get(
    ApiRouteTemplates.accountSession,
    AccountSessionResponseValidator,
    { auth: 'required' },
  )
}
