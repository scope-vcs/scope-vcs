import { execFileSync } from 'node:child_process';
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
const service = manifest.services.web.id;
const pin = { tag, artifacts };
const installers = [['install.sh', posixInstallScript], ['install.ps1', windowsInstallScript]].map(([path, render]) => ({
  url: new URL(path, cliPublicOrigin).href,
  expected: render(manifest.releaseAvailability.production.apiOrigin, pin, distribution.targets),
}));

execFileSync('railway', ['variable', 'set', '--project', projectId, '--environment', environmentId,
  '--service', service, '--skip-deploys', `SCOPE_CLI_RELEASE_${candidateProtocol}=${JSON.stringify(pin)}`], { stdio: ['ignore', 'ignore', 'inherit'] });
const components = process.env.SCOPE_DEFER_API === 'true' ? ['web', 'api'] : ['web'];
for (const component of components) {
  execFileSync('bash', ['deploy/scripts/deploy-railway.sh', manifest.services[component].id], {
    stdio: 'inherit',
    env: {
      ...process.env, RAILWAY_PROJECT_ID: projectId, SCOPE_RAILWAY_ENVIRONMENT_ID: environmentId,
      SCOPE_DEPLOYMENT_COMPONENT: component, SCOPE_DEPLOYMENT_SOURCE_SHA: sourceSha,
    },
  });
}
for (const { url, expected } of installers) {
  const actual = execFileSync('curl', ['--fail', '--silent', '--show-error', '--retry', '3', '--max-time', '15', url], { encoding: 'utf8' });
  if (actual !== expected) throw new Error(`${url} does not serve the verified installer for ${tag}.`);
}
appendFileSync(evidence, JSON.stringify({ component: 'cli-release', sourceSha, provider: 'github-release', evidenceId: tag }) + '\n');
