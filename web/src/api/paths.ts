import { buildApiPath } from './types.generated'

type QueryValue = string | number | null | undefined

export function apiPath(
  template: string,
  params: object = {},
  query: Readonly<Record<string, QueryValue>> = {},
) {
  const path = buildApiPath(template, Object.fromEntries(
    Object.entries(params).filter((entry): entry is [string, string] => typeof entry[1] === 'string'),
  ))
  const search = new URLSearchParams()
  for (const [name, value] of Object.entries(query)) {
    if (value !== undefined && value !== null && value !== '') search.set(name, String(value))
  }
  return search.size ? `${path}?${search}` : path
}
