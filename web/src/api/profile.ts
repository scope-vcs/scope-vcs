import { createApiClient } from '@/api/client'
import { loadCliInstallStateForRequest } from '@/api/cli-install'
import type { ProfileState } from './types'
import { apiPath } from './paths'
import { ApiRouteTemplates } from './types.generated'
import {
  AccountSessionResponseValidator,
  OwnerProfileResponseValidator,
} from './validators.generated'

export async function loadOwnerProfileForRequest(handle: string, preview: boolean): Promise<ProfileState> {
  const [account, profile, cliInstall] = await Promise.all([
    loadAccountSession('optional'),
    createApiClient().get(
      apiPath(ApiRouteTemplates.ownerRepositories, { handle }),
      OwnerProfileResponseValidator,
      { auth: preview ? 'none' : 'optional' },
    ),
    loadCliInstallStateForRequest(),
  ])

  return { ...cliInstall, account, profile }
}

export async function loadAuthenticatedAccountForRequest() {
  return loadAccountSession('required')
}

function loadAccountSession(auth: 'optional' | 'required') {
  return createApiClient().get(ApiRouteTemplates.accountSession, AccountSessionResponseValidator, { auth })
}
