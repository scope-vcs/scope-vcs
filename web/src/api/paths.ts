import { ApiRouteTemplates, buildApiPath } from './types.generated'

type PathKeys<Path extends string> =
  Path extends `${string}{${infer Key}}${infer Tail}` ? Key | PathKeys<Tail> : never

export function apiPath<Route extends keyof typeof ApiRouteTemplates>(
  route: Route,
  params: Record<PathKeys<(typeof ApiRouteTemplates)[Route]>, string>,
  query?: Record<string, string | number | null | undefined>,
) {
  const path = buildApiPath(ApiRouteTemplates[route], params)
  if (!query) return path

  const search = new URLSearchParams()
  for (const [key, value] of Object.entries(query)) {
    if (value !== null && value !== undefined && value !== '') search.set(key, String(value))
  }
  return search.size ? `${path}?${search}` : path
}
