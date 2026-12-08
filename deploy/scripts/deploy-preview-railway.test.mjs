import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';

const manifest = JSON.parse(readFileSync(new URL('../../.github/deployment-services.json', import.meta.url), 'utf8'));
const preview = '55555555-5555-4555-8555-555555555555';
const production = manifest.environments.production.environmentId;
const staging = manifest.environments.staging.environmentId;
const sourceSha = 'a'.repeat(40);

function deployPreview(t, env = {}) {
  const root = mkdtempSync(join(tmpdir(), 'scope-preview-deploy-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  mkdirSync(join(root, 'deploy/scripts'), { recursive: true });
  mkdirSync(join(root, '.github'));
  writeFileSync(join(root, '.github/deployment-services.json'), JSON.stringify(manifest));
  writeFileSync(join(root, 'prepared.json'), JSON.stringify({
    maintenanceSha256: 'b'.repeat(64),
    components: {
      'media-api': { image: 'image-media-api' },
      'media-worker': { image: 'image-media-worker' },
      api: { image: 'image-api' },
      web: { image: 'image-web' },
    },
  }));
  const record = 'import { appendFileSync } from "node:fs"; appendFileSync("events", `${process.env.SCOPE_DEPLOYMENT_COMPONENT ?? ""}|${process.argv.slice(1).join(" ")}\\n`);';
  writeFileSync(join(root, 'deploy/scripts/railway-artifact.mjs'), record);
  writeFileSync(join(root, 'deploy/scripts/deploy-railway-image.mjs'), record);
  writeFileSync(join(root, 'deploy/scripts/deploy-railway.sh'), 'printf "%s|deploy-railway.sh %s\\n" "${SCOPE_DEPLOYMENT_COMPONENT:-}" "$*" >> events\n');
  writeFileSync(join(root, 'deploy/scripts/railway-private-maintenance.sh'), `
    printf '|maintenance %s\\n' "$*" >> events
    if [[ "$2" == plan && -n "\${PLAN_FAILURE:-}" && ! -f reset_done ]]; then
      printf '%s\\n' "$PLAN_FAILURE" >&2
      exit 1
    fi
    if [[ "$2" == reset-preview ]]; then
      touch reset_done
    fi
  `);
  const result = spawnSync('bash', [new URL('./deploy-preview-railway.sh', import.meta.url).pathname], {
    cwd: root,
    encoding: 'utf8',
    env: {
      PATH: process.env.PATH,
      RAILWAY_TOKEN: 'preview-token',
      SCOPE_MAINTENANCE_BINARY: 'scope-maintenance',
      SCOPE_PREPARED_RELEASE_PATH: 'prepared.json',
      SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID: preview,
      SCOPE_DEPLOYMENT_SOURCE_SHA: sourceSha,
      ...env,
    },
  });
  let events = [];
  try { events = readFileSync(join(root, 'events'), 'utf8').trim().split('\n'); } catch (error) {
    if (error.code !== 'ENOENT') throw error;
  }
  return { ...result, events };
}

test('normal preview deploy runs plan, apply, verify and activates preview services without reset', (t) => {
  const result = deployPreview(t);
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.events.slice(2, 5), [
    `|maintenance ${preview} plan`,
    `|maintenance ${preview} apply`,
    `|maintenance ${preview} verify`,
  ]);
  assert.equal(result.events.some((event) => event.includes('reset-preview')), false);
});

test('preview deploy resets schema and retries plan when migration ledger diverges from canonical prefix', (t) => {
  const result = deployPreview(t, {
    PLAN_FAILURE: 'Error: Custom Error: Scope metadata migration ledger is not a canonical prefix: expected [m0136_a, m0137_b], found [m0136_b]',
  });
  assert.equal(result.status, 0, result.stderr);
  assert.deepEqual(result.events.slice(2, 7), [
    `|maintenance ${preview} plan`,
    `|maintenance ${preview} reset-preview`,
    `|maintenance ${preview} plan`,
    `|maintenance ${preview} apply`,
    `|maintenance ${preview} verify`,
  ]);
  assert.match(result.stderr, /resetting disposable preview schema/);
});

test('preview deploy stops without reset on unrelated plan failures', (t) => {
  const result = deployPreview(t, { PLAN_FAILURE: 'Error: connection refused' });
  assert.notEqual(result.status, 0);
  assert.deepEqual(result.events.slice(2), [`|maintenance ${preview} plan`]);
  assert.match(result.stderr, /connection refused/);
});

test('preview deploy refuses production, staging and account tokens before touching maintenance', (t) => {
  for (const env of [
    { SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID: production },
    { SCOPE_RAILWAY_PREVIEW_ENVIRONMENT_ID: staging },
    { RAILWAY_API_TOKEN: 'account-token' },
    { RAILWAY_TOKEN: '' },
  ]) {
    const result = deployPreview(t, env);
    assert.notEqual(result.status, 0);
    assert.deepEqual(result.events, []);
  }
});
