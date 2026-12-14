import assert from 'node:assert/strict'
import { spawnSync } from 'node:child_process'
import { chromium } from 'playwright'
import { verifyMedia } from './request-media.mjs'
import { ApiRouteTemplates, buildApiPath } from '../src/api/types.generated.ts'
import { requestAttachmentIdsInMarkdown } from '../src/features/requests/attachments/request-attachment-reference.ts'

const [repository, requestId] = process.argv.slice(2)
assert(process.argv.length === 4 && /^[\w-]+\/[\w.-]+$/.test(repository) && /^req_[\w-]+$/.test(requestId),
  'Usage: ./dev/check request-media OWNER/REPO REQUEST_ID')
const [owner, repo] = repository.split('/')
assert(repo !== '.' && repo !== '..', 'Invalid repository')
const params = { owner, repo, request_id: requestId }
const api = 'https://api.scopevcs.com'

function scope(args, input) {
  const result = spawnSync('scope', args, { input, encoding: 'utf8', timeout: 30_000, killSignal: 'SIGKILL' })
  if (result.error) throw new Error(`Could not run the Scope CLI (${result.error.code}). Run scope doctor.`)
  assert.equal(result.status, 0, `Scope CLI failed (exit ${result.status ?? result.signal}). Run scope doctor.`)
  return result.stdout
}

const version = scope(['--version'])
const protocol = version.match(/protocol (\d+)/)?.[1]
assert(protocol, 'Install the released Scope CLI')
const session = scope(['--api-url', api, 'git-credential', 'get'],
  `protocol=https\nhost=api.scopevcs.com\npath=git/private/${repository}\n\n`)
const token = session.match(/^password=(.+)$/m)?.[1]
assert(token, 'Run scope doctor and sign in to Scope')

async function read(path, range) {
  const headers = { authorization: `Bearer ${token}`, 'x-scope-cli-protocol': protocol }
  if (range) headers.range = range
  const response = await fetch(api + path, { headers, redirect: 'error', signal: AbortSignal.timeout(30_000) })
  if (!response.ok) await response.body?.cancel()
  if (response.status === 426) throw new Error('CLI protocol mismatch. Run scope doctor for upgrade instructions.')
  assert(response.ok, `Scope returned HTTP ${response.status} for ${path.split('?')[0]}`)
  return response
}

const requestResponse = await read(buildApiPath(ApiRouteTemplates.repoRequest, params))
const { request } = await requestResponse.json()
const ids = requestAttachmentIdsInMarkdown(request.description_markdown)
assert(ids.length, 'The saved request description contains no attachments')
const listResponse = await read(buildApiPath(ApiRouteTemplates.repoRequestAttachments, params))
const listed = await listResponse.json()
assert(listed.media_cache_key, 'Missing viewer media cache key')
const browser = await chromium.launch()
try {
  const page = await browser.newPage({ serviceWorkers: 'block' })
  for (const id of ids) {
    assert(/^[\w-]+$/.test(id), 'Invalid attachment reference')
    const attachment = listed.attachments.find(item => item.id === id && item.request_id === requestId)
    assert(attachment, `${id} is missing or inaccessible`)
    assert.equal(attachment.state, 'Ready', `${id} is ${attachment.state}`)
    const kinds = attachment.kind === 'Video' ? ['VideoPoster', 'VideoPlayback'] : ['ImagePreview']
    for (const kind of kinds) {
      const derivative = attachment.derivatives.find(item => item.kind === kind)
      assert(derivative, `${id} has no ${kind}`)
      const path = buildApiPath(ApiRouteTemplates.repoRequestAttachmentDerivative, {
        ...params, attachment_id: id, derivative_id: derivative.id,
      })
      const source = `${path}?k=${encodeURIComponent(listed.media_cache_key)}`
      await verifyMedia(page, path, derivative, range => read(source, range))
      console.log(`${id} ${kind} OK`)
    }
  }
} finally {
  await browser.close()
}
