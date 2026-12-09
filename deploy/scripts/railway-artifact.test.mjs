import { createHash } from 'node:crypto';
import test from 'node:test';
import assert from 'node:assert/strict';
import { activateArtifact, assertActivatedArtifact, validateMaintenanceArtifact, validatePreparedRelease } from './railway-artifact.mjs';

const sourceSha = 'a'.repeat(40);
const image = `ghcr.io/owner/repo/railway-private-api@sha256:${'b'.repeat(64)}`;
const release = () => ({ schemaVersion: 1, sourceSha, components: { api: { sourceSha, image, serviceId: 'api-id' } } });
const config = { deploy: { healthcheckPath: '/readyz', healthcheckTimeout: 60, overlapSeconds: 30, drainingSeconds: 30, numReplicas: 1 } };

test('release rejects mutable tags, missing components, wrong revision and wrong service before activation', () => {
  assert.throws(() => validatePreparedRelease(release(), { sourceSha: 'c'.repeat(40) }), /revision/);
  assert.throws(() => validatePreparedRelease(release(), { components: ['media-worker'] }), /missing media-worker/);
  assert.throws(() => validatePreparedRelease(release(), { services: { api: { id: 'wrong' } } }), /wrong service/);
  const mutable = release(); mutable.components.api.image = 'ghcr.io/owner/repo/railway-private-api:latest';
  assert.throws(() => validatePreparedRelease(mutable), /immutable/);
  const wrongSource = release(); wrongSource.components.api.sourceSha = 'c'.repeat(40);
  assert.throws(() => validatePreparedRelease(wrongSource), /source revision/);
});

test('activation uses environment-scoped update, verifies selected digest, and returns exact deployment ID', () => {
  const calls = [];
  const result = activateArtifact(release(), 'api', 'staging-id', { config, railway(query, variables) {
    calls.push({ query, variables });
    if (query.startsWith('mutation ActivateSource')) return { data: { serviceInstanceUpdate: true } };
    if (query.startsWith('query SelectedSource')) return { data: { serviceInstance: { source: { image, repo: null } } } };
    if (query.startsWith('query SelectedConfig')) return { data: { environment: { config: { services: { 'api-id': { source: { image } } } } } } };
    return { data: { serviceInstanceDeployV2: 'exact-deployment' } };
  } });
  assert.equal(result.deploymentId, 'exact-deployment');
  assert.equal(calls.length, 4);
  assert.ok(calls.every(({ variables }) => variables.environmentId === 'staging-id'));
  assert.ok(calls[0].query.includes('serviceInstanceUpdate'));
});

test('failed source verification prevents creating a deployment', () => {
  let calls = 0;
  assert.throws(() => activateArtifact(release(), 'api', 'staging-id', { config, railway() {
    calls += 1;
    return calls === 1 ? { data: { serviceInstanceUpdate: true } } : { data: { serviceInstance: { source: { image: 'wrong' } } } };
  } }), /read-back/);
  assert.equal(calls, 2);
});

test('canonical config mismatch prevents activation even when service instance read-back looks correct', () => {
  let calls = 0;
  assert.throws(() => activateArtifact(release(), 'api', 'staging-id', { config, railway(query) {
    calls += 1;
    if (query.startsWith('mutation ActivateSource')) return { data: { serviceInstanceUpdate: true } };
    if (query.startsWith('query SelectedSource')) return { data: { serviceInstance: { source: { image } } } };
    return { data: { environment: { config: { services: { 'api-id': { source: { repo: 'old/repo' } } } } } } };
  } }), /canonical environment/);
  assert.equal(calls, 3);
});

test('successful deployment must carry exact immutable artifact evidence', () => {
  const deployment = { id: 'exact-id', status: 'SUCCESS', serviceId: 'api-id', meta: { image, imageDigest: image.split('@')[1] } };
  assert.equal(assertActivatedArtifact(release(), 'api', deployment, { deploymentId: 'exact-id' }), deployment);
  assert.throws(() => assertActivatedArtifact(release(), 'api', deployment, { deploymentId: 'newer-id' }), /exact activated/);
  assert.throws(() => assertActivatedArtifact(release(), 'api', { ...deployment, status: 'BUILDING' }, { deploymentId: 'exact-id' }), /SUCCESS/);
  assert.throws(() => assertActivatedArtifact(release(), 'api', { ...deployment, meta: {} }, { deploymentId: 'exact-id' }), /no immutable/);
  assert.throws(() => assertActivatedArtifact(release(), 'api', { ...deployment, meta: { imageDigest: `sha256:${'c'.repeat(64)}` } }, { deploymentId: 'exact-id' }), /digest differs/);
  assert.throws(() => assertActivatedArtifact(release(), 'api', { ...deployment, meta: { ...deployment.meta, image: 'old:image' } }, { deploymentId: 'exact-id' }), /image differs/);
  assert.doesNotThrow(() => assertActivatedArtifact(release(), 'api', { ...deployment, meta: { serviceManifest: { source: { image } } } }, { deploymentId: 'exact-id' }));
});

test('maintenance binary is bound to the original prepared release', () => {
  const binary = Buffer.from('original maintenance binary');
  const hash = createHash('sha256').update(binary).digest('hex');
  const manifest = { ...release(), maintenanceSha256: hash };
  assert.equal(validateMaintenanceArtifact(manifest, binary), hash);
  assert.throws(() => validateMaintenanceArtifact(release(), binary), /missing its maintenance/);
  assert.throws(() => validateMaintenanceArtifact(manifest, Buffer.alloc(0)), /missing or empty/);
  assert.throws(() => validateMaintenanceArtifact(manifest, Buffer.from('rebuilt binary')), /does not match/);
});
