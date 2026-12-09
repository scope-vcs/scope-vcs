export type AnalyticsRoute = {
  name: string
  path: string
}

type AnalyticsRouteDecision =
  | { kind: 'excluded' }
  | { kind: 'tracked'; route: AnalyticsRoute }

const excluded = { kind: 'excluded' } as const
const tracked = (name: string, path: string): AnalyticsRouteDecision => ({
  kind: 'tracked',
  route: { name, path },
})

const routeDecisions = {
  '__root__': excluded,
  '/': tracked('home', '/'),
  '/settings': tracked('settings', '/settings'),
  '/cli-login': tracked('cli_login', '/cli-login'),
  '/github/setup': tracked('github_setup', '/github/setup'),
  '/licenses': tracked('licenses', '/licenses'),
  '/privacy': tracked('privacy', '/privacy'),
  '/terms': tracked('terms', '/terms'),
  '/invites/$token': tracked('invite', '/invite'),
  '/sign-in/$': tracked('sign_in', '/sign-in'),
  '/sign-up/$': tracked('sign_up', '/sign-up'),
  '/$owner': excluded,
  '/$owner/': tracked('owner', '/owner'),
  '/$owner/$repo': excluded,
  '/$owner/$repo/_code': excluded,
  '/$owner/$repo/_code/': tracked('repository_home', '/repository/home'),
  '/$owner/$repo/_code/code': tracked('repository_code', '/repository/code'),
  '/$owner/$repo/updates/$entryId': tracked('repository_update', '/repository/update'),
  '/$owner/$repo/requests': excluded,
  '/$owner/$repo/requests/': tracked(
    'repository_requests',
    '/repository/requests',
  ),
  '/$owner/$repo/requests/$requestId': excluded,
  '/$owner/$repo/requests/$requestId/_discussion': excluded,
  '/$owner/$repo/requests/$requestId/_discussion/': tracked(
    'request',
    '/repository/request',
  ),
  '/$owner/$repo/requests/$requestId/changes': tracked(
    'request_changes',
    '/repository/request/changes',
  ),
  '/$owner/$repo/runs': excluded,
  '/$owner/$repo/runs/': tracked('repository_runs', '/repository/runs'),
  '/$owner/$repo/runs/$runId': tracked('repository_run', '/repository/run'),
  '/$owner/$repo/settings': tracked(
    'repository_settings',
    '/repository/settings',
  ),
  '/api/media/$owner/$repo/$requestId/$attachmentId/derivatives/$derivativeId': excluded,
  '/api/media/$owner/$repo/$requestId/$attachmentId/original': excluded,
} satisfies Readonly<Record<string, AnalyticsRouteDecision>>

const routesByName = new Map(
  Object.values(routeDecisions).flatMap((decision) => (
    decision.kind === 'tracked'
      ? [[decision.route.name, decision.route] as const]
      : []
  )),
)

export function analyticsRouteDecisionForId(routeId: string | undefined) {
  if (!routeId || !(routeId in routeDecisions)) return null
  return routeDecisions[routeId as keyof typeof routeDecisions]
}

export function analyticsRouteIds() {
  return Object.keys(routeDecisions)
}

export function analyticsRouteForId(routeId: string | undefined) {
  const decision = analyticsRouteDecisionForId(routeId)
  return decision?.kind === 'tracked' ? decision.route : null
}

export function analyticsRouteForName(name: string) {
  return routesByName.get(name) ?? null
}

export function analyticsRouteForPathname(pathname: string) {
  const segments = pathname.split('/').filter(Boolean)
  let route: AnalyticsRoute | null = null
  let specificity = -1
  for (const [id, decision] of Object.entries(routeDecisions)) {
    if (decision.kind !== 'tracked') continue
    const pattern = id.split('/').filter((segment) => segment && !segment.startsWith('_'))
    const wildcard = pattern.at(-1) === '$'
    if (wildcard ? segments.length < pattern.length - 1 : segments.length !== pattern.length) {
      continue
    }
    let matchedSpecificity = 0
    const matches = pattern.every((segment, index) => {
      if (segment.startsWith('$')) return true
      matchedSpecificity += 1
      return segment === segments[index]
    })
    if (matches && matchedSpecificity > specificity) {
      route = decision.route
      specificity = matchedSpecificity
    }
  }
  return route
}
