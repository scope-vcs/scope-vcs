import assert from 'node:assert/strict';
import test from 'node:test';
import { productionTargetFromEnvironment, verifyProductionTarget } from './railway-production-target.mjs';

const region = 'us-east4-eqdc4a';
const target = productionTargetFromEnvironment({
  RAILWAY_PROJECT_ID: 'project', SCOPE_RAILWAY_ENVIRONMENT_ID: 'production-id',
  SCOPE_RAILWAY_API_SERVICE_ID: 'api', SCOPE_RAILWAY_WORKER_SERVICE_ID: 'worker',
  SCOPE_RAILWAY_MEDIA_SERVICE_ID: 'media', SCOPE_RAILWAY_MEDIA_WORKER_SERVICE_ID: 'media-worker',
  SCOPE_RAILWAY_DATABASE_SERVICE_ID: 'postgres', SCOPE_RAILWAY_API_REGION_ID: region,
  SCOPE_RAILWAY_WORKER_REGION_ID: region, SCOPE_RAILWAY_MEDIA_REGION_ID: region,
});
const ids = Object.values(target.services);

function state() {
  return {
    status: {
      id: 'project',
      environments: { edges: [{ node: { id: 'production-id', name: 'production' } }] },
      services: { edges: ids.map(({ id, name }) => ({ node: { id, name } })) },
    },
    services: ids.filter(({ id }) => id !== 'postgres').map(({ id }) => ({
      id, status: 'SUCCESS', replicas: { configured: 1, running: 1, crashed: 0 }, regions: [{ name: region, configured: 1 }],
    })),
    environmentConfig: { services: Object.fromEntries(ids.map(({ id }) => [id, {
      deploy: { multiRegionConfig: { [region]: { numReplicas: 1 } } },
    }])) },
  };
}

test('accepts the reviewed production target', () => {
  verifyProductionTarget(state(), target);
});

test('rejects a different project, environment, service, or live or stored region', () => {
  for (const [mutate, message] of [
    [(input) => { input.status.id = 'other'; }, /project ID/],
    [(input) => { input.status.environments.edges[0].node.name = 'staging'; }, /production environment/],
    [(input) => { input.status.services.edges.pop(); }, /scope-postgres does not match/],
    [(input) => { input.services = input.services.filter(({ id }) => id !== 'media'); }, /scope-media-api has no production state/],
    [(input) => { input.services[0].regions[0].name = 'us-west2'; }, /scope-api is not running in reviewed region/],
    [(input) => { input.environmentConfig.services.api.deploy.multiRegionConfig = { 'us-west2': { numReplicas: 1 } }; }, /scope-api stored region config/],
    [(input) => { input.environmentConfig.services.worker.deploy.multiRegionConfig[region].numReplicas = 2; }, /scope-run-worker stored region config/],
  ]) {
    const input = state();
    mutate(input);
    assert.throws(() => verifyProductionTarget(input, target), message);
  }
});

test('stopped regional services skip region checks', () => {
  const input = state();
  Object.assign(input.services.find(({ id }) => id === 'media'), { replicas: { configured: 0 }, regions: [] });
  input.environmentConfig.services.media.deploy.multiRegionConfig = {};
  verifyProductionTarget(input, target);
});
