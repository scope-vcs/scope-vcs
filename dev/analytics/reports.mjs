export function buildProductReports({ excludedUserIds = [], excludedRepositoryIds = [] } = {}) {
  const exclusions = [
    exclusion('distinct_id', excludedUserIds, /^scope_usr_[A-Za-z0-9_-]+$/),
    exclusion("coalesce(properties.repository_id, '')", excludedRepositoryIds, /^repoi_[A-Za-z0-9_-]+$/),
  ].filter(Boolean).join('\n    ')
  const events = `WITH product_events AS (
  SELECT event, timestamp, distinct_id, properties
  FROM events
  WHERE properties.environment = 'production'
    ${exclusions}
)`
  const report = (key, name, description, sql) => ({
    key, name, description,
    query: { kind: 'DataTableNode', source: { kind: 'HogQLQuery', query: `${events}${sql}` } },
  })

  return [
    report('browser-geography', 'Scope: browser pageviews by location',
      'Browser pageviews in the last 30 days by approximate GeoIP country, region and city. Counts are pageviews, not unique people: anonymous IDs reset on each page load. Unknown locations remain visible to show missing coverage.', `
SELECT coalesce(nullIf(properties.$geoip_country_name, ''), 'Unknown') AS country,
  coalesce(nullIf(properties.$geoip_subdivision_1_name, ''), 'Unknown') AS region,
  coalesce(nullIf(properties.$geoip_city_name, ''), 'Unknown') AS city,
  count() AS pageviews
FROM product_events
WHERE event = '$pageview' AND properties.source = 'browser'
  AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY country, region, city
ORDER BY pageviews DESC, country, region, city`),
    report('activation', 'Scope: account to first push',
      'Users created 7–37 days ago; CLI authentication and a first push, either initializing a repository or pushing to one they joined, must occur in order within 7 days of account creation. Latest 7 days excluded so the cohort has a full conversion window.', `,
  signups AS (
    SELECT distinct_id AS actor, min(timestamp) AS created
    FROM product_events WHERE event = 'account:user_create'
    GROUP BY actor HAVING created >= now() - INTERVAL 37 DAY AND created < now() - INTERVAL 7 DAY
  ), sessions AS (
    SELECT s.actor AS actor, s.created AS created, min(e.timestamp) AS authenticated
    FROM signups s JOIN product_events e ON s.actor = e.distinct_id
    WHERE e.event = 'cli:session_create' AND e.timestamp >= s.created
      AND e.timestamp <= s.created + INTERVAL 7 DAY
    GROUP BY s.actor, s.created
  ), pushed AS (
    SELECT s.actor AS actor FROM sessions s JOIN product_events e ON s.actor = e.distinct_id
    WHERE e.event IN ('repository:repository_initialize', 'repository:push_complete')
      AND e.timestamp >= s.authenticated AND e.timestamp <= s.created + INTERVAL 7 DAY
    GROUP BY s.actor
  )
SELECT * FROM (
SELECT 1 AS step, 'Account created' AS outcome, count() AS users FROM signups
UNION ALL SELECT 2, 'CLI authenticated', count() FROM sessions
UNION ALL SELECT 3, 'First push completed', count() FROM pushed
) ORDER BY step`),
    report('request-completion', 'Scope: request completion',
      'Requests first submitted in the past 30 days, correlated by request ID across actors. Includes open requests in the denominator. Discussions count across the request lifetime; one opened before submission counts as zero latency. Merges and closes count only after submission; a closed request is one closed without a merge. Durations are medians and 90th percentiles of observed outcomes; discussion is optional for merging.', `,
  submitted AS (
    SELECT properties.request_id AS request_id, min(timestamp) AS submitted_at
    FROM product_events WHERE event = 'request:request_submit' AND notEmpty(properties.request_id)
    GROUP BY request_id HAVING submitted_at >= now() - INTERVAL 30 DAY
  ), outcomes AS (
    SELECT s.request_id AS request_id, s.submitted_at AS submitted_at,
      countIf(e.event = 'discussion:discussion_create') > 0 AS discussed,
      countIf(e.event = 'request:request_merge' AND e.timestamp >= s.submitted_at) > 0 AS merged,
      countIf(e.event = 'request:request_merge' AND e.timestamp >= s.submitted_at
        AND e.properties.merge_mode = 'auto_merge') > 0 AS auto_merged,
      countIf(e.event = 'request:request_close' AND e.timestamp >= s.submitted_at) > 0 AS close_observed,
      minIf(e.timestamp, e.event = 'discussion:discussion_create') AS discussed_at,
      minIf(e.timestamp, e.event = 'request:request_merge' AND e.timestamp >= s.submitted_at) AS merged_at
    FROM submitted s LEFT JOIN product_events e ON s.request_id = e.properties.request_id
    GROUP BY s.request_id, s.submitted_at
  )
SELECT count() AS submitted_requests, countIf(discussed) AS discussed_requests,
  countIf(merged) AS merged_requests, countIf(auto_merged) AS auto_merged_requests,
  countIf(close_observed AND NOT merged) AS closed_requests,
  round(100.0 * countIf(merged) / nullIf(count(), 0), 1) AS merge_percent,
  round(100.0 * countIf(close_observed AND NOT merged) / nullIf(count(), 0), 1) AS close_percent,
  round(quantileIf(0.5)(greatest(0, dateDiff('second', submitted_at, discussed_at)), discussed)) AS p50_seconds_to_discussion,
  round(quantileIf(0.5)(dateDiff('second', submitted_at, merged_at), merged)) AS p50_seconds_to_merge,
  round(quantileIf(0.9)(dateDiff('second', submitted_at, merged_at), merged)) AS p90_seconds_to_merge
FROM outcomes`),
    report('repository-retention', 'Scope: weekly active and returning repositories',
      'Repository identity is the opaque incarnation ID. Activity means initialization, push, request submit/revision/merge, or discussion creation/reply. Returning means also active in the immediately preceding week. Current partial week excluded.', `,
  activity AS (
    SELECT toStartOfWeek(timestamp, 1) AS week, properties.repository_id AS repository_id
    FROM product_events
    WHERE event IN ('repository:repository_initialize', 'repository:push_complete',
      'request:request_submit', 'request:revision_create', 'request:request_merge',
      'discussion:discussion_create', 'discussion:reply_create')
      AND notEmpty(properties.repository_id)
      AND timestamp >= toStartOfWeek(now(), 1) - INTERVAL 13 WEEK
      AND timestamp < toStartOfWeek(now(), 1)
    GROUP BY week, repository_id
  )
SELECT a.week AS week, count() AS active_repositories,
  countIf(notEmpty(p.repository_id)) AS returning_repositories,
  round(100.0 * countIf(notEmpty(p.repository_id)) / nullIf(count(), 0), 1) AS returning_share_percent
FROM activity a LEFT JOIN activity p
  ON a.repository_id = p.repository_id AND a.week = p.week + INTERVAL 1 WEEK
WHERE a.week >= toStartOfWeek(now(), 1) - INTERVAL 12 WEEK
GROUP BY a.week ORDER BY a.week`),
    report('contributors', 'Scope: weekly active and returning contributors',
      'Users performing pushes, request work, ratings, discussion work or MCP tool calls. Returning contributors had an earlier observed activity week within the past year. Excludes the current partial week and system actors.', `,
  activity AS (
    SELECT toStartOfWeek(timestamp, 1) AS week, distinct_id AS actor
    FROM product_events WHERE event IN ('repository:repository_initialize', 'repository:push_complete',
      'request:request_start', 'request:request_submit', 'request:revision_create', 'request:request_merge',
      'request:request_close', 'request:request_reopen', 'request:rating_create',
      'discussion:discussion_create', 'discussion:reply_create', 'discussion:discussion_resolve',
      'mcp:tool_call')
      AND startsWith(distinct_id, 'scope_usr_')
      AND timestamp >= toStartOfWeek(now(), 1) - INTERVAL 52 WEEK
      AND timestamp < toStartOfWeek(now(), 1)
    GROUP BY week, actor
  ), first_seen AS (SELECT actor, min(week) AS first_week FROM activity GROUP BY actor)
SELECT a.week AS week, count() AS active_contributors,
  countIf(f.first_week < a.week) AS returning_contributors
FROM activity a JOIN first_seen f ON a.actor = f.actor
WHERE a.week >= toStartOfWeek(now(), 1) - INTERVAL 12 WEEK
GROUP BY a.week ORDER BY a.week`),
    report('run-log-timing', 'Scope: run log time to text',
      'Run page log opens in the last 7 days, from the run list click, job click or navigation start to the first painted log text. Stored share is the percent of opens whose log Scope already kept instead of fetching it from GitHub.', `
SELECT properties.trigger AS trigger, count() AS samples,
  round(quantile(0.5)(toFloat(properties.duration_ms))) AS p50_ms,
  round(quantile(0.75)(toFloat(properties.duration_ms))) AS p75_ms,
  round(quantile(0.95)(toFloat(properties.duration_ms))) AS p95_ms,
  round(100.0 * avg(properties.log_source = 'stored'), 1) AS stored_percent
FROM product_events
WHERE event = 'runs:log_timing' AND timestamp >= now() - INTERVAL 7 DAY
GROUP BY trigger
ORDER BY trigger`),
    report('cli-downloads', 'Scope: CLI downloads',
      'CLI binary downloads in the last 30 days through the tracked download route, by release, platform and installer. Counts are downloads, not people: the route records no visitor identity. A direct installer means the link was opened without an install script.', `
SELECT properties.version AS release, properties.os AS os, properties.arch AS arch,
  properties.installer AS installer, count() AS downloads
FROM product_events
WHERE event = 'cli:artifact_download' AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY release, os, arch, installer
ORDER BY downloads DESC, release, os, arch, installer`),
    report('operation-failures', 'Scope: operation failures',
      'Failed logins, pushes, submits and merges in the last 30 days by operation, failure reason and source, with the 95th percentile time spent before failing.', `
SELECT properties.operation AS operation, properties.reason AS reason, properties.source AS source,
  count() AS failures,
  round(quantile(0.95)(toFloat(properties.duration_ms))) AS p95_ms
FROM product_events
WHERE event = 'operation:failure' AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY operation, reason, source
ORDER BY failures DESC, operation, reason, source`),
    report('frontend-diagnostics', 'Scope: frontend errors',
      'Browser errors in the last 7 days by route, origin, kind and web release. Counts are error reports, not affected people.', `
SELECT properties.route_name AS route_name, properties.error_origin AS error_origin,
  properties.error_kind AS error_kind, properties.release AS release, count() AS errors
FROM product_events
WHERE event = 'diagnostics:frontend_error' AND timestamp >= now() - INTERVAL 7 DAY
GROUP BY route_name, error_origin, error_kind, release
ORDER BY errors DESC, route_name, error_origin, error_kind, release`),
    report('web-vitals', 'Scope: web vitals',
      'Core Web Vitals reported by browsers in the last 7 days by route. CLS is unitless; INP and LCP are milliseconds.', `
SELECT properties.route_name AS route_name, properties.metric AS metric, count() AS samples,
  round(quantile(0.5)(toFloat(properties.value)), 3) AS p50,
  round(quantile(0.75)(toFloat(properties.value)), 3) AS p75,
  round(quantile(0.95)(toFloat(properties.value)), 3) AS p95
FROM product_events
WHERE event = 'diagnostics:web_vital' AND timestamp >= now() - INTERVAL 7 DAY
GROUP BY route_name, metric
ORDER BY route_name, metric`),
    report('request-quality-and-channels', 'Scope: request activity by channel',
      'Request lifecycle events and ratings in the last 30 days by the channel that emitted them: CLI, web, auto-merge or API. Stacked share is the percent of starts, submits, revisions and merges made on a stacked request.', `
SELECT properties.source AS channel,
  countIf(event = 'request:request_start') AS starts,
  countIf(event = 'request:request_submit') AS submits,
  countIf(event = 'request:revision_create') AS revisions,
  countIf(event = 'request:request_merge') AS merges,
  countIf(event = 'request:request_close') AS closes,
  countIf(event = 'request:request_reopen') AS reopens,
  countIf(event = 'request:rating_create') AS ratings,
  round(avgIf(toFloat(properties.score), event = 'request:rating_create'), 2) AS avg_score,
  round(100.0 * countIf(properties.is_stacked = true) / nullIf(countIf(event IN ('request:request_start',
    'request:request_submit', 'request:revision_create', 'request:request_merge')), 0), 1) AS stacked_share_percent
FROM product_events
WHERE event IN ('request:request_start', 'request:request_submit', 'request:revision_create',
    'request:request_merge', 'request:request_close', 'request:request_reopen', 'request:rating_create')
  AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY channel
ORDER BY channel`),
    report('mcp-tool-usage', 'Scope: MCP tool usage',
      'MCP tool calls in the last 30 days by tool, protocol era and outcome, with distinct calling actors and latency percentiles.', `
SELECT properties.tool AS tool, properties.protocol_era AS protocol_era, properties.outcome AS outcome,
  count() AS calls, count(DISTINCT distinct_id) AS unique_actors,
  round(quantile(0.5)(toFloat(properties.duration_ms))) AS p50_ms,
  round(quantile(0.95)(toFloat(properties.duration_ms))) AS p95_ms
FROM product_events
WHERE event = 'mcp:tool_call' AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY tool, protocol_era, outcome
ORDER BY calls DESC, tool, protocol_era, outcome`),
    report('collaboration-and-churn', 'Scope: collaboration, integrations and churn',
      'Invitations, GitHub connections, required check updates and workflow runs, auto-merge authorizations, cancellations and stops, and account or repository deletions in the last 30 days. Detail is the invite kind, required check count, workflow conclusion or auto-merge stop reason where the event carries one.', `
SELECT event,
  CASE event
    WHEN 'repository:invite_create' THEN properties.invite_kind
    WHEN 'github:required_checks_update' THEN toString(properties.check_count)
    WHEN 'github:workflow_run_complete' THEN properties.conclusion
    WHEN 'request:auto_merge_stop' THEN properties.stop_reason
    ELSE ''
  END AS detail,
  count() AS events, count(DISTINCT distinct_id) AS actors
FROM product_events
WHERE event IN ('repository:invite_create', 'repository:invite_accept', 'account:user_delete',
    'repository:repository_delete', 'github:repository_connect', 'github:repository_disconnect',
    'github:required_checks_update', 'github:workflow_run_complete', 'request:auto_merge_authorize',
    'request:auto_merge_cancel', 'request:auto_merge_stop')
  AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY event, detail
ORDER BY event, events DESC, detail`),
    report('marketing-and-routes', 'Scope: pageviews and install calls to action',
      'Browser pageviews and install calls to action in the last 30 days by route. Counts are events, not unique people. Copy percent is install command copies per pageview on the same route.', `
SELECT properties.route_name AS route_name,
  countIf(event = '$pageview') AS pageviews,
  countIf(event = 'marketing:cta_click' AND properties.action = 'scroll_install') AS install_scrolls,
  countIf(event = 'marketing:cta_click' AND properties.action = 'copy_install_command'
    AND properties.platform = 'posix') AS posix_install_copies,
  countIf(event = 'marketing:cta_click' AND properties.action = 'copy_install_command'
    AND properties.platform = 'windows') AS windows_install_copies,
  round(100.0 * countIf(event = 'marketing:cta_click' AND properties.action = 'copy_install_command')
    / nullIf(countIf(event = '$pageview'), 0), 1) AS install_copy_percent
FROM product_events
WHERE event IN ('$pageview', 'marketing:cta_click') AND timestamp >= now() - INTERVAL 30 DAY
GROUP BY route_name
ORDER BY pageviews DESC, route_name`),
  ]
}

function exclusion(property, ids, pattern) {
  if (!Array.isArray(ids) || ids.some((id) => typeof id !== 'string' || !pattern.test(id))) {
    throw new Error(`Invalid opaque IDs for ${property}`)
  }
  return ids.length ? `AND ${property} NOT IN (${[...new Set(ids)].map((id) => `'${id}'`).join(', ')})` : ''
}
