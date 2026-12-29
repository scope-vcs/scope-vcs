import { spawn } from 'node:child_process'
import { createSign, generateKeyPairSync } from 'node:crypto'
import { createServer } from 'node:http'
import { setTimeout as delay } from 'node:timers/promises'
import { fileURLToPath } from 'node:url'

const builtServer = fileURLToPath(new URL('../.output/server/index.mjs', import.meta.url))
const HOST = 'app.scope.test'
export const REQUEST_ID = `req_${'a'.repeat(32)}`
export const RUN_ID = 41
export const HOSTILE = '</script><script>globalThis.broke=1</script><!--<img src=x onerror=globalThis.broke=1>\u2028'

const { privateKey, publicKey } = generateKeyPairSync('rsa', { modulusLength: 2048 })
const encoded = (value) => Buffer.from(JSON.stringify(value)).toString('base64url')

function token(viewer) {
  const now = Math.floor(Date.now() / 1000)
  const body = `${encoded({ alg: 'RS256', typ: 'JWT', kid: 'test' })}.${encoded({
    iss: 'https://clerk.scope.test', sub: viewer, sid: `sess_${viewer}`, iat: now - 5, nbf: now - 5, exp: now + 60, fva: [0, -1], sts: 'active', v: 2,
  })}`
  return `${body}.${createSign('RSA-SHA256').update(body).sign(privateKey, 'base64url')}`
}

export const cookiesFor = (viewer) => viewer
  ? `__session=${token(viewer)}; __client_uat=${Math.floor(Date.now() / 1000) - 60}`
  : ''

const viewerOf = (authorization) => authorization
  ? JSON.parse(Buffer.from(authorization.split('.')[1], 'base64url')).sub
  : null

const README = {
  long: Array.from({ length: 60 }, (_, part) => `## Part ${part}\n\nText with [a link](other.md) and **more**.`).join('\n\n'),
  heavy: `${'|'.repeat(121_000)}the last word`,
}

export const OID = 'b'.repeat(40)
const AT = 1_798_000_000
const ACTORS = { owner: 'Owner', member: 'Member', limited: 'Member' }
const VIEWS = [
  { id: 'public', name: 'Public', zones: ['public'], readers: 'anyone' },
  { id: 'private', name: 'Private', zones: 'all', readers: 'assigned' },
]

export const mark = (viewer, view) => `MARK-${viewer ?? 'anonymous'}-${view ?? 'any'}-MARK`

const repository = (actor, name, marked) => ({
  description: marked, website_url: null, id: `acme/${name}`, owner_handle: 'acme', name, git_remote_url: 'https://api.scope.test/git', lifecycle_state: 'Ready', vcs_backend: 'native',
  change_version: 1, content_version: 1, zones: ['public', 'private'], views: VIEWS, open_request_count: 1,
  access: { actor, view: actor === 'Public' ? 'public' : 'private', can_push: false, can_change_file_visibility: false, can_manage_members: false, can_delete_repo: false },
})

function answer(viewer, path, query) {
  const actor = ACTORS[viewer] ?? 'Public'
  const view = query.get('view') ?? 'any'
  const marked = mark(viewer, view)
  if (path === '/v1/repos/adamblumoff/scope-vcs') {
    return { ...repository(actor, 'scope-vcs', marked), owner_handle: 'adamblumoff', id: 'adamblumoff/scope-vcs' }
  }
  if (path === '/v1/repos/adamblumoff/scope-vcs/home/effective' && actor === 'Owner') {
    const counts = Array.from({ length: 35 }, (_, i) => [new Date(Date.UTC(2026, 10, 23 + i)).toISOString().slice(0, 10), i])
    return { version: 1, html: '<a href="scope:requests">Review</a><scope-requests/><scope-runs/>', daily_merges: Object.fromEntries(counts) }
  }
  path = path.replace('/v1/repos/adamblumoff/scope-vcs/', '/v1/repos/acme/scope-vcs/')
  if (path === '/v1/account/theme') return { version: 1, theme: JSON.stringify({ name: marked }) }
  if (path === '/v1/session') return { identity: null, user: viewer && { id: 'usr', handle: viewer, email: `${viewer}@scope.test`, email_verified: true } }
  if (path === '/v1/users/acme/repos') return { handle: 'acme', repositories: [repository(actor, 'app', marked)] }
  const [, name, rest = ''] = path.match(/^\/v1\/repos\/acme\/([^/]+)\/?(.*)$/) ?? []
  if (!name || (name === 'vault-kept' && actor === 'Public') || name === 'vault-none') return null
  const mergeability = { status: 'NotMaintainer', current_main_oid: OID, request_head_oid: OID, reason: 'repo maintainer required', conflicts: null }
  const change = { branch_name: 'fix', base: { kind: 'main', review_base_oid: OID }, base_version: 1, stack_status: 'main', stack_depth: 1, main_ancestor_oid: OID, head_oid: OID, pushed_at_unix: AT }
  const summary = { stack_parent: null, id: REQUEST_ID, handle: 'fix', title: marked, author_user_id: 'usr', author_role: 'Owner', view: 'public', change, state: 'Open', submitted_at_unix: AT, updated_at_unix: AT, mergeability }
  const settled = { status: 'completed', conclusion: 'success' }
  const run = { id: RUN_ID, workflow_name: marked, branch: 'main', head_oid: OID, event: 'push', ...settled, html_url: 'https://example.com/run', run_started_at_unix: AT, updated_at_unix: AT + 30, request_id: null }
  const empty = { requests: [], next_cursor: null, next_attention_at_unix: null }
  switch (rest) {
    case '': {
      const repo = repository(actor, name, marked)
      if (viewer === 'limited') repo.access.view = 'public'
      return repo
    }
    case 'home/effective': case 'home/repository': return name === 'plain'
      ? { version: 0, html: null }
      : { version: 1, html: `<h1>${marked}</h1><scope-description/><scope-files/><scope-updates/>` }
    case 'github/workflow-runs': return { configured: true, github: { actions_url: 'https://example.com/actions', workflow_runs: [run], next_cursor: null } }
    case `github/workflow-runs/${RUN_ID}`: return {
      run, jobs_not_read_yet: false, opening_job_id: 51,
      jobs: [{ id: 51, name: 'test', ...settled, started_at_unix: AT, completed_at_unix: AT + 30, html_url: 'https://example.com/job', steps: [{ number: 1, name: 'Run tests', ...settled, started_at_unix: AT, completed_at_unix: AT + 30 }] }],
      opening_job_log: { state: 'kept', text: `${new Date(AT * 1000).toISOString()} log for ${marked} ${HOSTILE}\n`, truncated: false, fetched: false },
    }
    case 'github/workflow-names': return { workflows: [] }
    case 'files': return [{ path: '/README.md', oid: OID, tracked: true, label: 'public' }, { path: `/${marked}.ts`, oid: OID, tracked: true, label: 'public' }]
    case 'files/content': return { path: query.get('path'), oid: OID, label: 'public', size_bytes: 200, content: { kind: 'text', text: README[name] ?? `// ${marked} ${HOSTILE}\n` } }
    case 'languages': return [{ name: 'TypeScript', color: '#2F74C0', bytes: 10 }]
    case 'history': return {
      feed: query.get('feed'), view, repo_id: `acme/${name}`, generation: 'one', head_oid: OID, next_cursor: null,
      entries: [{ occurred_at_unix: AT, id: OID, source_id: OID, parent_id: null, kind: 'push', author: 'acme', message: marked, file_change_count: 1, visibility_summary: { entered_count: 0, left_count: 0 }, views: null }],
    }
    case `history/${OID}`: return {
      native_commits: null, view, repo_id: `acme/${name}`, occurred_at_unix: AT, id: OID, source_id: OID, older_source_id: null, newer_source_id: null, kind: 'push', author: 'acme', message: `${marked} ${HOSTILE}`, file_change_count: 1,
      visibility_summary: { entered_count: 0, left_count: 0 }, files: [{ path: '/fix.ts', kind: 'Modified', old_mode: '100644', new_mode: '100644', old_oid: OID, new_oid: 'c'.repeat(40), label: 'public' }], visibility_changes: [], views: null,
    }
    case 'requests/backlog': return { requests: [], next_cursor: null, total: 0 }
    case 'requests/queue/bootstrap': return {
      active: { ...empty, requests: [{
        attention_at_unix: AT, approach_ids: [], approach_title: null, open_approaches: 0, request: { ...summary, diff_stat: null }, author: { id: 'usr', handle: 'acme' }, author_record: null, claimer: null, next_step: 'wait', check_triage: null,
        attention: { group: 'waiting', stack_group: 'waiting', state: 'active', reason: 'open', activity_version: 1, through_activity_version: 1, snoozed_until_unix: null, revision: 0, can_claim: false, can_set_aside: false, can_restore: false, can_release: false },
      }] },
      unclaimed: empty, set_aside: empty, done: empty,
    }
    case `requests/${REQUEST_ID}/attachments/limits`: return {
      accepted_photo_media_types: ['image/png'], accepted_video_media_types: ['video/mp4'], max_photo_bytes: 1, max_video_bytes: 1, max_video_duration_seconds: 1, max_attachments_per_content: 1, max_request_source_bytes: 1,
      max_repository_storage_bytes: 1, max_photo_pixels: 1, preferred_part_bytes: 1, max_concurrent_parts: 1, incomplete_upload_ttl_seconds: 1, unbound_attachment_ttl_seconds: 1,
    }
    case `requests/${REQUEST_ID}/attachments`: return { attachments: [], media_cache_key: marked }
    case `requests/${REQUEST_ID}/presentation`: return { version: 0, revision_id: 'rev', presentation: null }
    case `requests/${REQUEST_ID}/timeline`: return {
      next_cursor: null, snapshot_version: 1,
      discussions: [{
        id: 'discussion_one', request_id: REQUEST_ID, client_discussion_id: 'c1', opened_position: 1, last_activity_position: 1, author: { kind: 'user', id: 'usr', handle: 'acme' }, body_markdown: `${marked} ${HOSTILE}`,
        anchor: null, status: 'Open', reply_count: 0, read_through_position: 0, unread_count: 0, latest_replies: [], created_at_unix: AT, resolved_at_unix: null, resolved_by: null,
      }],
    }
    case `requests/${REQUEST_ID}/state`: return {
      viewer: null,
      detail: {
        stack_navigation: { parent: null, ancestors: [], ancestors_unavailable: false, children: { requests: [], next_cursor: null } },
        request: {
          ...summary, description_markdown: `${marked} ${HOSTILE}`, ask: null, activity_version: 1, closed_at_unix: null, closed_by_user_id: null, close_reason: null, merged_at_unix: null, merged_by_user_id: null, merged_head_oid: null,
          merged_main_oid: null, created_at_unix: AT, invitees: [],
          permissions: Object.fromEntries(['can_view_activity', 'can_open_discussion', 'can_reply_to_discussion', 'can_wait_after_reply', 'can_comment_on_change', 'can_edit_identity', 'can_read_change', 'can_pull_branch', 'can_push_branch', 'can_submit', 'can_start_work', 'can_release_work', 'can_attach_change', 'can_manage_invitees', 'can_leave_request', 'can_close', 'can_reopen', 'can_merge'].map((name) => [name, false])),
        },
        author: { id: 'usr', handle: 'acme' }, author_record: null, claimer: null, closer: null, asker: null, diff_stat: null, links: { resolves: [], resolved_by: [], close_named: null, alternatives: [], derived_from: [], revision_id: null }, resolution_rollup: { total: 0, merged: 0, open: 0 },
      },
      checks: {
        request_id: REQUEST_ID, head_oid: OID, state: 'no-checks', outcome: 'clear', message: null, checks: [], can_approve: false, github_push: null, github_pull_request: null, review_bots: [], review_bots_enforced: false,
        changes_github_workflows: false, changes_build_scripts: false, private_request_on_public_github: false, mergeability,
      },
      auto_merge: { request_id: REQUEST_ID, revision_id: 'rev', head_oid: OID, intent: null, waiting_reason: null, can_enable: false, can_cancel: false },
    }
  }
  if (rest === `requests/${REQUEST_ID}/changes`) {
    const commit = { oid: OID, parent_oids: [], author: 'acme', authored_at_unix: AT, message: marked, change_count: 1, files: [], files_truncated: false }
    return {
      comparison: {
        revision_id: 'rev', mode: 'request', base_oid: OID, head_oid: OID, inspection: 'Complete',
        files: [{ path: '/fix.ts', old_path: null, kind: 'Modified', old_mode: '100644', new_mode: '100644', old_oid: OID, new_oid: 'c'.repeat(40), label: 'public', lines: { kind: 'text', additions: 1, deletions: 1 } }],
      },
      review_revision_id: 'rev', has_earlier_revisions: false,
      revisions: [{ base: change.base, base_version: 1, id: 'rev', position: 1, actor: { id: 'usr', handle: 'acme' }, old_head_oid: null, new_head_oid: OID, commits: [commit], inspection: 'Complete', created_at_unix: AT }],
    }
  }
  if (rest === `requests/${REQUEST_ID}/changes/rev/file-diff`) {
    const code = `// ${marked} ${HOSTILE}</div><div data-line="1" data-line-type="change-addition">`
    const metrics = { bytes: 200, lines: 1, max_line_bytes: 200 }
    return {
      path: '/fix.ts', old_path: null, kind: 'Modified', old_mode: '100644', new_mode: '100644', old_content: null, new_content: null,
      patch: { unified: `--- a/fix.ts\n+++ b/fix.ts\n@@ -1,1 +1,1 @@\n-${code}\n+${code} // changed\n`, old_text: metrics, new_text: metrics },
    }
  }
  if (rest.startsWith('theme/')) return { version: 1, theme: JSON.stringify({ name: marked }) }
  return undefined
}

function crossing() {
  const waiting = new Map()
  let pages = 1
  const release = (call) => {
    const held = waiting.get(call)
    waiting.delete(call)
    clearTimeout(held?.timer)
    for (const answerNow of held?.pages.reverse() ?? []) answerNow()
  }
  return {
    expect: (count) => { pages = count },
    turn: (call) => new Promise((resolve) => {
      if (!waiting.has(call)) waiting.set(call, { pages: [], timer: setTimeout(release, 150, call) })
      const held = waiting.get(call)
      held.pages.push(resolve)
      if (held.pages.length >= pages) release(call)
    }),
  }
}

async function listen(handler) {
  const server = createServer(handler)
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve))
  return { server, url: `http://127.0.0.1:${server.address().port}` }
}

const send = (response, status, body) => {
  response.writeHead(status, { 'content-type': 'application/json' })
  response.end(JSON.stringify(body))
}

export async function startStack(environment = {}, firstFailure = null) {
  const calls = crossing()
  const open = new Set()
  const unknown = new Set()
  const beforeReady = []
  let ready = false
  let failure = firstFailure
  const api = await listen(async (request, response) => {
    const { pathname, searchParams } = new URL(request.url, 'http://api')
    if (pathname === '/readyz') {
      ready = true
      return send(response, 200, { status: 'ready' })
    }
    if (!ready) beforeReady.push(`${request.headers.authorization ? 'signed in' : 'signed out'} ${request.method} ${pathname}`)
    open.add(pathname)
    response.once('close', () => open.delete(pathname))
    if (failure === 'silent' || (failure instanceof RegExp && failure.test(pathname))) return
    if (failure === 'broken') return send(response, 500, { code: 'internal_error', message: 'connect ECONNREFUSED database.internal', retryable: true })
    await calls.turn(pathname)
    const body = answer(viewerOf(request.headers.authorization), pathname, searchParams)
    if (body === undefined) unknown.add(pathname)
    return body
      ? send(response, 200, body)
      : send(response, 404, { code: 'not_found', message: 'not found', retryable: false })
  })
  const clerk = await listen((request, response) => {
    const viewer = request.url.match(/\/sessions\/sess_(\w+)\/tokens\/scope_api/)?.[1]
    send(response, viewer ? 200 : 404, viewer ? { object: 'token', jwt: token(viewer) } : {})
  })
  const free = await listen(() => {})
  const { port } = free.server.address()
  await new Promise((resolve) => free.server.close(resolve))
  const publishableKey = `pk_live_${Buffer.from('clerk.scope.test$').toString('base64')}`
  let output = ''
  const web = spawn(process.execPath, [builtServer], {
    env: {
      ...process.env,
      NODE_ENV: 'production', HOST: '127.0.0.1', PORT: String(port),
      SCOPE_API_INTERNAL_URL: api.url, SCOPE_API_PUBLIC_URL: 'https://api.scope.test', SCOPE_CLI_INSTALL_URL: 'https://cli.scope.test',
      CLERK_API_URL: clerk.url, CLERK_SECRET_KEY: 'sk_live_test', CLERK_JWT_KEY: publicKey.export({ type: 'spki', format: 'pem' }),
      CLERK_PUBLISHABLE_KEY: publishableKey, VITE_CLERK_PUBLISHABLE_KEY: publishableKey, CLERK_TELEMETRY_DISABLED: '1',
      ...environment,
    },
    stdio: ['ignore', 'pipe', 'pipe'],
  })
  for (const stream of [web.stdout, web.stderr]) stream.on('data', (chunk) => { output = (output + chunk).slice(-8_000) })
  const headers = { accept: 'text/html', host: HOST, 'x-forwarded-host': HOST, 'x-forwarded-proto': 'https' }
  for (let attempt = 0; ; attempt++) {
    const up = await fetch(`http://127.0.0.1:${port}/readyz`).then((response) => response.ok, () => false)
    if (up) break
    if (attempt > 300 || web.exitCode !== null) throw new Error(`The built web server did not start.\n${output}`)
    await delay(100)
  }
  return {
    beforeReady,
    calls,
    open,
    unknown,
    fail: (kind) => { failure = kind },
    async load(viewer, path, signal, cookie = cookiesFor(viewer)) {
      const response = await fetch(`http://127.0.0.1:${port}${path}`, { headers: { ...headers, cookie }, redirect: 'manual', signal })
      return { status: response.status, headers: response.headers, html: await response.text(), signedInAt: cookie.match(/__client_uat=(\d+)/)?.[1] ?? '' }
    },
    async stop() {
      const stopped = new Promise((resolve) => web.once('exit', resolve))
      web.kill('SIGKILL')
      await stopped
      for (const { server } of [api, clerk]) {
        server.closeAllConnections()
        await new Promise((resolve) => server.close(resolve))
      }
    },
  }
}
