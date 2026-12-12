import { createApiClient } from '@/api/client'
import { noContent } from '@/api/http'
import { apiPath } from './paths'
import { ApiRouteTemplates } from './types.generated'
import {
  BrowserLoginCompleteResponseValidator,
  CliExchangeGrantResponseValidator,
  CliSessionsResponseValidator,
  DeviceLoginCompleteResponseValidator,
} from './validators.generated'

export type CompleteCliLoginInput = { code: string }
export type CompleteBrowserCliLoginInput = { requestId: string }
export type RevokeCliSessionInput = { sessionId: string }

export function parseCompleteCliLoginInput(input: unknown): CompleteCliLoginInput {
  const code = (input as Partial<CompleteCliLoginInput> | null)?.code
  const normalized = typeof code === 'string'
    ? code.trim().replaceAll('-', '').replace(/\s/g, '').toUpperCase()
    : ''
  if (!normalized) {
    throw new Error('CLI login code is required.')
  }
  return { code: normalized }
}

export function parseCompleteBrowserCliLoginInput(input: unknown): CompleteBrowserCliLoginInput {
  return { requestId: prefixedId((input as Partial<CompleteBrowserCliLoginInput> | null)?.requestId, 'cli_browser_', 'CLI browser login request is invalid.') }
}

export function parseRevokeCliSessionInput(input: unknown): RevokeCliSessionInput {
  return { sessionId: prefixedId((input as Partial<RevokeCliSessionInput> | null)?.sessionId, 'cli_sess_', 'CLI session is invalid.') }
}

function prefixedId(value: unknown, prefix: string, message: string) {
  const id = typeof value === 'string' ? value.trim() : ''
  if (!id.startsWith(prefix)) throw new Error(message)
  return id
}

export async function completeCliLoginForRequest(data: CompleteCliLoginInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.cliDeviceLoginComplete, { user_code: data.code }),
    DeviceLoginCompleteResponseValidator,
    { auth: 'required' },
  )
}

export async function completeBrowserCliLoginForRequest(data: CompleteBrowserCliLoginInput) {
  return createApiClient().post(
    apiPath(ApiRouteTemplates.cliBrowserLoginComplete, { request_id: data.requestId }),
    BrowserLoginCompleteResponseValidator,
    { auth: 'required' },
  )
}

export async function createCliExchangeGrantForRequest() {
  return createApiClient().post(
    ApiRouteTemplates.cliExchangeGrants,
    CliExchangeGrantResponseValidator,
    { auth: 'required' },
  )
}

export async function listCliSessionsForRequest() {
  return createApiClient().get(ApiRouteTemplates.cliSessions, CliSessionsResponseValidator, { auth: 'required' })
}

export async function revokeCliSessionForRequest(data: RevokeCliSessionInput) {
  return createApiClient().delete(
    apiPath(ApiRouteTemplates.cliSessionById, { session_id: data.sessionId }),
    noContent,
    { auth: 'required' },
  )
}
