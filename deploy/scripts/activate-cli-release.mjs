import { execFileSync, spawnSync } from 'node:child_process';
import { appendFileSync, readFileSync } from 'node:fs';
import manifest from '../../.github/deployment-services.json' with { type: 'json' };
import distribution from '../../cli/distribution/targets.json' with { type: 'json' };
import { posixInstallScript, windowsInstallScript } from '../../web/src/server/cli-installer-scripts.ts';
import { candidateProtocol } from './cli-protocol.mjs';
import { cliReleaseTag } from './cli-release-manifest.mjs';

const { GITHUB_SHA: sourceSha, SCOPE_DEPLOYMENT_EVIDENCE_PATH: evidence } = process.env;
const { tag, artifacts, sourceSha: revision } = JSON.parse(readFileSync('cli/dist/cli-release.json', 'utf8'));
if (!evidence || revision !== sourceSha || tag !== cliReleaseTag(sourceSha)) {
  throw new Error('Installer activation requires a matching release manifest and deployment evidence path.');
}

const { environmentId, cliPublicOrigin } = manifest.environments.production;
const { projectId } = manifest.railway;
const { apiOrigin } = manifest.releaseAvailability.production;
const service = manifest.services.web.id;
const pin = { tag, artifacts };
const installers = [['install.sh', posixInstallScript], ['install.ps1', windowsInstallScript]].map(([path, render]) => ({
  url: new URL(path, cliPublicOrigin).href,
  expected: render(apiOrigin, pin, distribution.targets),
}));

execFileSync('railway', ['variable', 'set', '--project', projectId, '--environment', environmentId,
  '--service', service, '--skip-deploys', `SCOPE_CLI_RELEASE_${candidateProtocol}=${JSON.stringify(pin)}`], { stdio: ['ignore', 'ignore', 'inherit'] });

function activateWeb() {
  execFileSync('bash', ['deploy/scripts/deploy-railway.sh', service], {
    stdio: 'inherit',
    env: {
      ...process.env, RAILWAY_PROJECT_ID: projectId, SCOPE_RAILWAY_ENVIRONMENT_ID: environmentId,
      SCOPE_DEPLOYMENT_COMPONENT: 'web', SCOPE_DEPLOYMENT_SOURCE_SHA: sourceSha,
    },
  });
}

function migrateAndActivateBackend() {
  const backend = JSON.parse(process.env.SCOPE_RELEASE_COMPONENTS).filter(component => !['web', 'cli-release'].includes(component));
  execFileSync('bash', ['deploy/scripts/deploy-production-railway.sh'], {
    stdio: 'inherit',
    env: {
      ...process.env, SCOPE_DEFER_API: 'false', SCOPE_RELEASE_COMPONENTS: JSON.stringify(backend),
      SCOPE_DEPLOYMENT_SOURCE_SHA: sourceSha,
    },
  });
}

function currentApiIsReady() {
  const { status } = spawnSync('curl', ['--fail', '--silent', '--show-error', '--retry', '3', '--max-time', '15',
    new URL('readyz', apiOrigin).href], { stdio: ['ignore', 'ignore', 'inherit'] });
  return status === 0;
}

if (process.env.SCOPE_DEFER_API !== 'true') {
  activateWeb();
} else if (currentApiIsReady()) {
  activateWeb();
  migrateAndActivateBackend();
} else {
  migrateAndActivateBackend();
  activateWeb();
}
for (const { url, expected } of installers) {
  const actual = execFileSync('curl', ['--fail', '--silent', '--show-error', '--retry', '3', '--max-time', '15', url], { encoding: 'utf8' });
  if (actual !== expected) throw new Error(`${url} does not serve the verified installer for ${tag}.`);
}
appendFileSync(evidence, JSON.stringify({ component: 'cli-release', sourceSha, provider: 'github-release', evidenceId: tag }) + '\n');
