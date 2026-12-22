import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import test from 'node:test';
import manifest from '../../.github/deployment-services.json' with { type: 'json' };
import distribution from '../../cli/distribution/targets.json' with { type: 'json' };
import { posixInstallScript, windowsInstallScript } from '../../web/src/server/cli-installer-scripts.ts';
import { candidateProtocol, deferForProtocol } from './cli-protocol.mjs';
import { cliReleaseManifest, cliReleaseTag } from './cli-release-manifest.mjs';

test('a missing release can be published only against its original tag commit', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'scope-cli-tag-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const sourceSha = 'a'.repeat(40);
  const tag = cliReleaseTag(sourceSha);
  writeFileSync(join(root, 'gh'), `#!/bin/bash
    [[ "$1" == api && "$2" == "repos/test/scope/git/ref/tags/${tag}" && -n "$TAG_SHA" ]] || exit 1
    echo "$TAG_SHA"
  `, { mode: 0o755 });
  const check = sha => spawnSync('bash', [
    new URL('./reuse-cli-release.sh', import.meta.url).pathname, tag, join(root, 'manifest'),
  ], {
    encoding: 'utf8',
    env: { PATH: `${root}:/usr/bin`, GITHUB_REPOSITORY: 'test/scope', GITHUB_SHA: sourceSha, TAG_SHA: sha },
  });
  assert.notEqual(check('').status, 0);
  assert.notEqual(check('b'.repeat(40)).status, 0);
  const matching = check(sourceSha);
  assert.equal(matching.status, 0, matching.stderr);
  assert.equal(matching.stdout.trim(), 'exists=false');
});

test('a protocol change moves the database with the backend, after the installer unless the API is already down', (t) => {
  const root = mkdtempSync(join(tmpdir(), 'scope-activate-cli-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const release = cliReleaseManifest('a'.repeat(40), distribution.targets, name => Buffer.from(name));
  const { sourceSha, tag, artifacts } = release;
  const origin = manifest.environments.production.cliPublicOrigin;
  const api = manifest.releaseAvailability.production.apiOrigin;
  mkdirSync(join(root, 'cli/dist'), { recursive: true });
  mkdirSync(join(root, 'deploy/scripts'), { recursive: true });
  writeFileSync(join(root, 'cli/dist/cli-release.json'), JSON.stringify(release));
  writeFileSync(join(root, 'install.sh'), posixInstallScript(api, release, distribution.targets));
  writeFileSync(join(root, 'install.ps1'), windowsInstallScript(api, release, distribution.targets));
  writeFileSync(join(root, 'railway'), `#!/bin/bash
    [[ "$*" == *"--skip-deploys"* ]] || exit 1
    echo "\${!#}" >> events
    [[ "$FAIL" != pin ]]
  `, { mode: 0o755 });
  writeFileSync(join(root, 'deploy/scripts/deploy-railway.sh'), `
    echo "deploy $SCOPE_DEPLOYMENT_COMPONENT $1" >> events
    [[ "$FAIL" != "$SCOPE_DEPLOYMENT_COMPONENT" ]] || exit 1
    echo '{"component":"'"$SCOPE_DEPLOYMENT_COMPONENT"'"}' >> evidence
  `);
  writeFileSync(join(root, 'deploy/scripts/deploy-production-railway.sh'), `
    echo "migrate and deploy $SCOPE_RELEASE_COMPONENTS defer=$SCOPE_DEFER_API" >> events
    [[ "$FAIL" != backend ]] || exit 1
    echo '{"component":"backend"}' >> evidence
  `);
  writeFileSync(join(root, 'curl'), `#!/bin/bash
    url="\${!#}"
    if [[ "$url" == */readyz ]]; then [[ "$API" == up ]]; exit; fi
    echo "$url" >> events
    if [[ "$url" == */"$FAIL" ]]; then echo stale; else cat "\${url##*/}"; fi
  `, { mode: 0o755 });

  const pin = `SCOPE_CLI_RELEASE_${candidateProtocol}=${JSON.stringify({ tag, artifacts })}`;
  const web = `deploy web ${manifest.services.web.id}`;
  const backend = 'migrate and deploy ["media-worker","api"] defer=false';
  const installers = [`${origin}/install.sh`, `${origin}/install.ps1`];
  const deployed = { web: { component: 'web' }, backend: { component: 'backend' } };
  const cli = { component: 'cli-release', sourceSha, provider: 'github-release', evidenceId: tag };
  for (const { failure = '', api = 'up', deferred = true, events: expectedEvents, evidence: expectedEvidence } of [
    { failure: 'pin', events: [pin], evidence: [] },
    { failure: 'web', events: [pin, web], evidence: [] },
    { failure: 'backend', events: [pin, web, backend], evidence: [deployed.web] },
    { failure: 'install.sh', events: [pin, web, backend, installers[0]], evidence: [deployed.web, deployed.backend] },
    { failure: 'install.ps1', events: [pin, web, backend, ...installers], evidence: [deployed.web, deployed.backend] },
    { events: [pin, web, backend, ...installers], evidence: [deployed.web, deployed.backend, cli] },
    { api: 'down', events: [pin, backend, web, ...installers], evidence: [deployed.backend, deployed.web, cli] },
    { api: 'down', failure: 'backend', events: [pin, backend], evidence: [] },
    { deferred: false, events: [pin, web, ...installers], evidence: [deployed.web, cli] },
  ]) {
    writeFileSync(join(root, 'evidence'), '');
    writeFileSync(join(root, 'events'), '');
    const result = spawnSync(process.execPath, [new URL('./activate-cli-release.mjs', import.meta.url).pathname], {
      cwd: root, encoding: 'utf8',
      env: { PATH: `${root}:/usr/bin`, FAIL: failure, API: api, SCOPE_DEFER_API: String(deferred), SCOPE_RELEASE_COMPONENTS: '["media-worker","api","web","cli-release"]', GITHUB_SHA: sourceSha, SCOPE_DEPLOYMENT_EVIDENCE_PATH: 'evidence' },
    });
    const events = readFileSync(join(root, 'events'), 'utf8').trim().split('\n');
    const evidence = readFileSync(join(root, 'evidence'), 'utf8').split('\n').filter(Boolean).map(JSON.parse);
    assert.deepEqual(events, expectedEvents, result.stderr);
    assert.equal(result.status, failure ? 1 : 0, result.stderr);
    assert.deepEqual(evidence, expectedEvidence, failure);
  }
});

test('only a coordinated release can change an unknown or different deployed protocol', () => {
  for (const current of [null, candidateProtocol - 1, candidateProtocol + 1]) {
    assert.equal(deferForProtocol(['api', 'web', 'cli-release'], current), true);
    for (const selected of [['api'], ['web', 'cli-release'], ['api', 'web']]) {
      assert.throws(() => deferForProtocol(selected, current), /scope all/);
      assert.equal(deferForProtocol(selected, candidateProtocol), false);
    }
  }
});
