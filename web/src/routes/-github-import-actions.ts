import {
  currentWebOrigin,
  importGitHubRepositoryForRequest,
  setRepoGitHubMainSyncForRequest,
  startGitHubImportAuthorizationForRequest,
} from '@/api/github'
import {
  parseGitHubAuthorizeInput,
  parseImportGitHubRepositoryInput,
  parseSetRepoGitHubMainSyncInput,
} from '@/api/github-inputs'
import { createServerFn } from '@tanstack/react-start'

const startGitHubImportAuthorizationFn = createServerFn({ method: 'POST' })
  .validator(parseGitHubAuthorizeInput)
  .handler(({ data }) => startGitHubImportAuthorizationForRequest(data))

export function startGitHubImportAuthorization() {
  return startGitHubImportAuthorizationFn({ data: { web_origin: currentWebOrigin() } })
}

export const importGitHubRepository = createServerFn({ method: 'POST' })
  .validator(parseImportGitHubRepositoryInput)
  .handler(({ data }) => importGitHubRepositoryForRequest(data))

export const setRepoGitHubMainSync = createServerFn({ method: 'POST' })
  .validator(parseSetRepoGitHubMainSyncInput)
  .handler(({ data }) => setRepoGitHubMainSyncForRequest(data))
