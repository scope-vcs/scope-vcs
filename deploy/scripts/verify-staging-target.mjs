import assert from 'node:assert/strict'
import { resolve } from 'node:path'
import { pathToFileURL } from 'node:url'

const requiredServices = ['run-worker', 'media-api', 'media-worker', 'api', 'web']

export function verifyStagingTarget({ manifest, services, status }) {
  const railway = manifest?.railway
  assertObject(railway, 'manifest.railway')
  assertObject(manifest.environments.staging, 'manifest.environments.staging')

  const projectId = requiredString(railway.projectId, 'Railway project ID')
  const productionEnvironmentId = requiredString(
    manifest.environments.production.environmentId,
    'Railway production environment ID',
  )
  const stagingEnvironmentId = requiredString(
    manifest.environments.staging.environmentId,
    'Railway staging environment ID',
  )
  const stagingEnvironmentName = requiredString(
    manifest.environments.staging.environmentName,
    'Railway staging environment name',
  )
  assert.notEqual(
    stagingEnvironmentId,
    productionEnvironmentId,
    'Railway staging environment must differ from production',
  )
  assert.equal(status?.id, projectId, 'Railway project does not match the manifest')

  const environments = status?.environments?.edges?.map(({ node }) => node) ?? []
  assert(
    environments.some(
      ({ id, name }) =>
        id === stagingEnvironmentId && name === stagingEnvironmentName,
    ),
    'Railway staging environment does not match the manifest',
  )

  const manifestServices = manifest?.services
  assertObject(manifestServices, 'manifest.services')
  const expected = [
    {
      id: requiredString(railway.databaseServiceId, 'Railway database service ID'),
      name: 'scope-postgres',
    },
    ...requiredServices.map((key) => {
      const service = manifestServices[key]
      assertObject(service, `manifest.services.${key}`)
      return {
        id: requiredString(service.id, `${key} service ID`),
        name: requiredString(service.name, `${key} service name`),
      }
    }),
  ]

  assert(Array.isArray(services), 'Railway service state must be an array')
  for (const service of expected) {
    assert(
      services.some(({ id, name }) => id === service.id && name === service.name),
      `Railway service ${service.name} does not match the manifest`,
    )
  }

  for (const key of ['apiDomain', 'webDomain']) {
    const domain = requiredString(manifest.environments.staging[key], `staging ${key}`)
    assert.match(
      domain,
      /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)+$/,
      `staging ${key} must be a hostname without a scheme or path`,
    )
  }
  const mediaDomain = requiredString(
    manifest.mediaResources?.staging?.gatewayDomain,
    'staging media gateway domain',
  )
  assert.match(mediaDomain, /^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?(?:\.[a-z0-9](?:[a-z0-9-]*[a-z0-9])?)+$/)
  requiredString(manifest.mediaResources?.bucket?.id, 'media bucket ID')

  return {
    productionEnvironmentId,
    projectId,
    stagingEnvironmentId,
    stagingEnvironmentName,
  }
}

export function verifyStagingTopology({ manifest, services }) {
  const railway = manifest?.railway
  assertObject(railway, 'manifest.railway')
  assertObject(manifest.environments.staging, 'manifest.environments.staging')
  assertObject(manifest?.services, 'manifest.services')
  assert(Array.isArray(services), 'Railway service state must be an array')

  for (const name of ['api', 'run-worker', 'media-api', 'media-worker']) {
    const serviceId = requiredString(manifest.services[name]?.id, `${name} service ID`)
    const service = services.find((candidate) => candidate.id === serviceId)
    const replicas = service?.replicas ?? {}
    assert(
      service?.status === 'SUCCESS' &&
        replicas.configured === 1 &&
        replicas.running === 1 &&
        (replicas.crashed ?? 0) === 0,
      `Staging ${name} must have exactly one healthy replica`,
    )
  }
}

function assertObject(value, name) {
  assert(value && typeof value === 'object' && !Array.isArray(value), `${name} is required`)
}

function requiredString(value, name) {
  assert(typeof value === 'string' && value.length > 0, `${name} is required`)
  return value
}

if (import.meta.url === pathToFileURL(resolve(process.argv[1])).href) {
  const input = {
    manifest: parseEnvironmentJson('SCOPE_DEPLOYMENT_MANIFEST_JSON'),
    services: parseEnvironmentJson('SCOPE_RAILWAY_SERVICES_JSON'),
    status: parseEnvironmentJson('SCOPE_RAILWAY_STATUS_JSON'),
  }
  const result = verifyStagingTarget(input)
  if (process.env.SCOPE_VERIFY_STAGING_TOPOLOGY === '1') verifyStagingTopology(input)
  process.stdout.write(`${JSON.stringify(result)}\n`)
}

function parseEnvironmentJson(name) {
  const value = process.env[name]
  assert(value, `${name} is required`)
  return JSON.parse(value)
}
