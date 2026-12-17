import manifest from '../../.github/deployment-services.json' with { type: 'json' }

const { apiOrigin } = manifest.releaseAvailability.production
const issuer = 'https://clerk.scopevcs.com'

async function metadata(url) {
  const response = await fetch(url, { redirect: 'error', signal: AbortSignal.timeout(15_000) })
  if (!response.ok) throw new Error(`${url} returned ${response.status}`)
  const data = await response.json()
  const scopes = data.scopes_supported
  if (!Array.isArray(scopes) || !scopes.length || !scopes.every(key => typeof key === 'string' && key)) {
    throw new Error(`Missing or invalid scopes_supported at ${url}`)
  }
  return data
}

const resource = await metadata(`${apiOrigin}/.well-known/oauth-protected-resource/mcp`)
const provider = await metadata(`${issuer}/.well-known/oauth-authorization-server`)
if (provider.issuer !== issuer || resource.authorization_servers?.[0] !== issuer || resource.resource !== `${apiOrigin}/mcp`) {
  throw new Error('Production MCP metadata does not match the expected resource and Clerk issuer')
}
const missing = resource.scopes_supported.filter(key => !provider.scopes_supported.includes(key))
if (missing.length) {
  throw new Error(`Clerk does not advertise MCP permissions: ${missing.join(', ')}. Check the OAuth catalog and dynamic client allowlist.`)
}
console.log(`Clerk advertises all ${resource.scopes_supported.length} production MCP permissions.`)
