import assert from 'node:assert/strict'
import test from 'node:test'
import {
  validateRustBoundaries,
  validateLintTables,
  validateStandaloneManifests,
} from './check-rust-boundaries.mjs'

const cliRoot = '/repo/cli'

function dependency(name, kind = null) {
  return { kind, name, source: null }
}

function packageFixture(name, dependencies = []) {
  return { dependencies, id: `path+file:///repo/${name}#0.1.0`, name }
}

function metadata(packages, workspaceRoot = '/repo') {
  return {
    packages,
    workspace_members: packages.map(({ id }) => id),
    workspace_root: workspaceRoot,
  }
}

function validMainMetadata() {
  return metadata([
    packageFixture('scope-domain'),
    packageFixture('scope-git-process'),
    packageFixture('scope-api-contract', [dependency('scope-domain')]),
    packageFixture('scope-content-lifecycle', [dependency('scope-domain')]),
    packageFixture('scope-dependency-analyzer', [dependency('scope-domain')]),
    packageFixture('scope-vcs', [dependency('scope-domain')]),
    packageFixture('api', [dependency('scope-content-lifecycle'), dependency('scope-dependency-analyzer')]),
  ])
}

function validCliMetadata() {
  return metadata([
    packageFixture('scope-cli', [
      dependency('scope-domain'),
      dependency('scope-api-contract'),
      dependency('scope-dependency-analyzer'),
      dependency('scope-vcs'),
    ]),
  ], cliRoot)
}

test('accepts domain leaves, narrow contracts, and standalone CLI', () => {
  const result = validateRustBoundaries(validMainMetadata(), validCliMetadata(), cliRoot)
  assert.deepEqual(result.errors, [])
})

test('rejects outward domain dependencies and reusable-to-application edges', () => {
  const main = validMainMetadata()
  main.packages.find(({ name }) => name === 'scope-domain').dependencies.push(dependency('scope-api-contract'))
  main.packages.find(({ name }) => name === 'scope-content-lifecycle').dependencies.push(dependency('api'))
  const result = validateRustBoundaries(main, validCliMetadata(), cliRoot)
  assert.ok(result.errors.some((error) => error.includes('scope-domain: domain leaf')))
  assert.ok(result.errors.some((error) => error.includes('reusable package depends on application api')))
})

test('rejects broad contracts', () => {
  const main = validMainMetadata()
  main.packages.find(({ name }) => name === 'scope-api-contract').dependencies.push(dependency('scope-content-lifecycle'))
  const result = validateRustBoundaries(main, validCliMetadata(), cliRoot)
  assert.ok(result.errors.some((error) => error.includes('scope-api-contract: contract depends on')))
})

test('keeps the VCS engine on the domain leaf only', () => {
  const main = validMainMetadata()
  main.packages.find(({ name }) => name === 'scope-vcs').dependencies.push(dependency('scope-content-lifecycle'))
  const result = validateRustBoundaries(main, validCliMetadata(), cliRoot)
  assert.ok(result.errors.includes('scope-vcs: engine depends on scope-content-lifecycle'))

  const missing = metadata(validMainMetadata().packages.filter(({ name }) => name !== 'scope-vcs'))
  assert.ok(validateRustBoundaries(missing, validCliMetadata(), cliRoot).errors
    .includes('scope-vcs: required engine package is missing from the main workspace'))
})

test('rejects OpenTelemetry dependencies outside scope-service-runtime', () => {
  const main = validMainMetadata()
  main.packages.find(({ name }) => name === 'scope-domain').dependencies.push(dependency('opentelemetry'))
  main.packages.find(({ name }) => name === 'api').dependencies.push(dependency('tracing-opentelemetry'))
  main.packages.push(packageFixture('scope-service-runtime', [dependency('opentelemetry_sdk')]))
  main.workspace_members.push(main.packages.at(-1).id)
  const cli = validCliMetadata()
  cli.packages[0].dependencies.push(dependency('axum-tracing-opentelemetry', 'dev'))
  const result = validateRustBoundaries(main, cli, cliRoot)
  assert.ok(result.errors.some((error) => error.includes('scope-domain: OpenTelemetry dependency')))
  assert.ok(result.errors.some((error) => error.includes('api: OpenTelemetry dependency')))
  assert.ok(result.errors.some((error) => error.includes('scope-cli: OpenTelemetry dependency')))
  assert.ok(!result.errors.some((error) => error.includes('scope-service-runtime: OpenTelemetry dependency')))
})

test('ignores dev-only test support and protects CLI independence', () => {
  const main = validMainMetadata()
  main.packages.find(({ name }) => name === 'scope-domain').dependencies.push(dependency('scope-api-contract', 'dev'))
  const cli = validCliMetadata()
  cli.workspace_root = '/repo'
  cli.packages[0].dependencies.push(dependency('scope-content-lifecycle'))
  const result = validateRustBoundaries(main, cli, cliRoot)
  assert.ok(!result.errors.some((error) => error.includes('scope-domain')))
  assert.ok(result.errors.some((error) => error.includes('workspace root')))
  assert.ok(result.errors.some((error) => error.includes('unexpected local dependency')))
})

test('keeps CLI-staged dependency manifests self-contained', () => {
  assert.deepEqual(validateStandaloneManifests({
    'scope-api-contract': '[package]\nversion = "0.1.0"\n',
    'scope-domain': '[dependencies]\nserde = "1"\n',
  }), [])
  assert.deepEqual(validateStandaloneManifests({
    'scope-domain': '[package]\nversion.workspace = true\n',
    'scope-api-contract': '[dependencies]\nscope_domain.workspace = true\n',
  }), [
    'scope-domain: manifest must stay self-contained for standalone CLI staging',
    'scope-api-contract: manifest must stay self-contained for standalone CLI staging',
  ])
})

test('keeps standalone lint tables identical to the workspace table', () => {
  const workspace = '[workspace.lints.rust]\nunsafe_code = "warn"\n\n[workspace.lints.clippy]\nunwrap_used = "warn"\n\n[profile.dev]\n'
  const matching = '[package]\nname = "a"\n\n[lints.rust]\nunsafe_code = "warn"\n\n[lints.clippy]\nunwrap_used = "warn"\n'
  assert.deepEqual(validateLintTables(workspace, { a: matching }), [])
  assert.deepEqual(validateLintTables(workspace, {
    drifted: matching.replace('unwrap_used = "warn"', 'unwrap_used = "allow"'),
    missing: '[package]\nname = "b"\n',
  }), [
    'missing: [lints.rust] must match [workspace.lints.rust] in Cargo.toml',
    'drifted: [lints.clippy] must match [workspace.lints.clippy] in Cargo.toml',
    'missing: [lints.clippy] must match [workspace.lints.clippy] in Cargo.toml',
  ])
})
