import { isAccessDeniedError, loadJson, stripTrailingSlash } from './http'
import { markFailedAnswer } from '../lib/failed-answer'
import { untilPageEnds } from '../lib/page-loads'
import { SignInRequiredError } from './sign-in-required'
import type { ApiValidator } from './validators.generated'

const localApiBase = 'http://localhost:8080'
const localCliInstallBase = 'http://localhost:8787'
const cliInstallUrlEnv = 'SCOPE_CLI_INSTALL_URL'
const internalApiUrlEnv = 'SCOPE_API_INTERNAL_URL'
const publicApiUrlEnv = 'SCOPE_API_PUBLIC_URL'
const clerkApiTokenTemplateEnv = 'SCOPE_CLERK_API_TOKEN_TEMPLATE'
const nodeEnv = 'NODE_ENV'
const defaultClerkApiTokenTemplate = 'scope_api'

type ApiAuthMode = 'none' | 'optional' | 'required'

type ApiRequestOptions = {
  auth?: ApiAuthMode
  body?: unknown
  signal?: AbortSignal
  maxResponseBytes?: number
}

export type ApiClient = ReturnType<typeof createApiClient>

export function createApiClient() {
  let tokenPromise: Promise<string | null> | undefined

  async function request<T>(
    method: string,
    path: string,
    validator: ApiValidator<T>,
    options: ApiRequestOptions = {},
  ): Promise<T> {
    const headers = new Headers()
    if (options.body !== undefined) {
      headers.set('content-type', 'application/json')
    }

    const authMode = options.auth ?? 'none'
    if (authMode !== 'none') {
      const token = await requestAuthToken()
      if (!token && authMode === 'required') {
        throw new SignInRequiredError()
      }
      if (token) {
        headers.set('authorization', `Bearer ${token}`)
      }
    }

    return loadJson(`${getApiConnection()}${path}`, validator, {
      body:
        options.body === undefined ? undefined : JSON.stringify(options.body),
      headers,
      method,
      signal: untilPageEnds(options.signal),
    }, options.maxResponseBytes).catch((error: unknown) => {
      if (!isAccessDeniedError(error)) markFailedAnswer()
      throw error
    })
  }

  async function requestAuthToken() {
    tokenPromise ??= readClerkApiToken()
    return tokenPromise
  }

  return {
    delete: <T>(path: string, validator: ApiValidator<T>, options?: ApiRequestOptions) =>
      request('DELETE', path, validator, options),
    get: <T>(path: string, validator: ApiValidator<T>, options?: ApiRequestOptions) =>
      request('GET', path, validator, options),
    patch: <T>(path: string, validator: ApiValidator<T>, options?: ApiRequestOptions) =>
      request('PATCH', path, validator, options),
    post: <T>(path: string, validator: ApiValidator<T>, options?: ApiRequestOptions) =>
      request('POST', path, validator, options),
    put: <T>(path: string, validator: ApiValidator<T>, options?: ApiRequestOptions) =>
      request('PUT', path, validator, options),
  }
}

async function readClerkApiToken() {
  const { readClerkApiToken } = await import('@/server/clerk-api-token')
  return readClerkApiToken(clerkApiTokenTemplate())
}

export function clerkApiTokenTemplate() {
  return runtimeEnv(clerkApiTokenTemplateEnv) ?? defaultClerkApiTokenTemplate
}

export function getApiConnection(action = 'loading repositories') {
  return configuredApiConnection(internalApiUrlEnv, action)
}

export function getPublicApiConnection(action = 'building public API URL') {
  return configuredApiConnection(publicApiUrlEnv, action)
}

export function getCliInstallConnection(action = 'building CLI install command') {
  return configuredConnection(cliInstallUrlEnv, localCliInstallBase, action)
}

function configuredApiConnection(envName: string, action: string) {
  return configuredConnection(envName, localApiBase, action)
}

function configuredConnection(envName: string, fallback: string, action: string) {
  const envBase = runtimeEnv(envName)
  if (envBase) {
    return stripTrailingSlash(envBase)
  }

  if (runtimeEnv(nodeEnv) === 'development') {
    return fallback
  }

  throw new Error(`Set ${envName} before ${action}.`)
}

function runtimeEnv(name: string) {
  if (typeof process === 'undefined') {
    return undefined
  }

  return process.env[name]?.trim()
}
