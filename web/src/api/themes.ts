import { createApiClient } from './client'
import { HttpError } from './http'
import { object, parseRepoParams, text } from './input-primitives'
import { apiPath } from './paths'
import { ApiRouteTemplates, type PublishTheme } from './types.generated'
import { ThemeResponseValidator } from './validators.generated'

export function themeTarget(input: unknown) {
  const { target } = object(input)
  if (target === 'account') return { target } as const
  if (target !== 'personal' && target !== 'repository') throw new Error('Unknown theme target.')
  return { ...parseRepoParams(input), target } as const
}

type Target = ReturnType<typeof themeTarget>

export function parseThemeUpdate(input: unknown) {
  const { theme, expected_version } = object(input)
  if (typeof expected_version !== 'number' || !Number.isSafeInteger(expected_version) || expected_version < 0) {
    throw new Error('Missing theme version.')
  }
  return { ...themeTarget(input), expected_version, theme: theme === null ? null : text(theme, 'Theme', 16384) }
}

function path(data: Target) {
  return data.target === 'account' ? ApiRouteTemplates.accountTheme : apiPath(ApiRouteTemplates.repoTheme, data)
}

export function readTheme(data: Target) {
  return createApiClient().get(path(data), ThemeResponseValidator, {
    auth: data.target === 'repository' ? 'optional' : 'required',
  })
}

export async function writeTheme(data: Target & PublishTheme) {
  try {
    const value = await createApiClient().put(path(data), ThemeResponseValidator, {
      auth: 'required', body: { expected_version: data.expected_version, theme: data.theme },
    })
    return { value }
  } catch (error) {
    if (error instanceof HttpError && error.status === 409) return { conflict: true }
    if (error instanceof HttpError && error.status === 400) return { message: error.message }
    throw error
  }
}
