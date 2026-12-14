import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { mkdirSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { dirname, join } from 'node:path';
import test from 'node:test';
import { candidateProtocol } from './cli-protocol.mjs';
import { checkAncestry } from './production-deployment-progress.mjs';

function history(t) {
  t.mock.property(process, 'env', { PATH: process.env.PATH });
  const cwd = process.cwd();
  const root = mkdtempSync(join(tmpdir(), 'scope-release-history-'));
  t.after(() => {
    process.chdir(cwd);
    rmSync(root, { recursive: true, force: true });
  });
  process.chdir(root);
  const git = (...args) => execFileSync('git', args, { encoding: 'utf8' }).trim();
  git('init', '--quiet', '--object-format=sha1');
  git('config', 'user.name', 'Release Test');
  git('config', 'user.email', 'release@example.invalid');
  const contract = 'crates/scope-api-contract/src/cli_compatibility.rs';
  mkdirSync(dirname(contract), { recursive: true });
  return (version, parent) => {
    writeFileSync(contract, `pub const CLI_PROTOCOL_VERSION: u32 = ${version};\n`);
    git('add', contract);
    return git('commit-tree', git('write-tree'), '-m', `Protocol ${version}`, ...(parent ? ['-p', parent] : []));
  };
}

test('release reruns must include every previously deployed revision', (t) => {
  const commit = history(t);
  const ancestor = commit(1);
  const candidate = commit(2, ancestor);
  const newer = commit(3, candidate);
  const unrelated = commit(4);
  const deployments = { api: { sourceSha: ancestor }, web: { sourceSha: candidate }, 'media-worker': null };
  checkAncestry(deployments, candidate);
  for (const sourceSha of [newer, unrelated, 'f'.repeat(40)]) {
    assert.throws(() => checkAncestry({ ...deployments, 'media-worker': { sourceSha } }, candidate), /media-worker/);
  }
  assert.throws(() => checkAncestry({}, 'HEAD'), /full release revision/);
});

test('release planning reads the deployed API contract from Git before emitting the workflow output', (t) => {
  const commit = history(t);
  const previous = commit(candidateProtocol + 1);
  const current = commit(candidateProtocol, previous);
  const plan = (api, selected) => spawnSync(process.execPath, [new URL('./cli-protocol.mjs', import.meta.url).pathname], {
    encoding: 'utf8',
    env: { PATH: process.env.PATH, DEPLOYED_REVISIONS: JSON.stringify({ api }), SCOPE_RELEASE_COMPONENTS: JSON.stringify(selected) },
  });
  const all = ['api', 'web', 'cli-release'];
  for (const [api, deferred] of [[current, false], [previous, true], ['f'.repeat(40), true], [null, true]]) {
    const result = plan(api, all);
    assert.equal(result.status, 0, result.stderr);
    assert.equal(result.stdout, `defer_api=${deferred}\n`);
  }
  const partial = plan(previous, ['api', 'web']);
  assert.notEqual(partial.status, 0);
  assert.match(partial.stderr, /scope all/);
  assert.equal(partial.stdout, '');
});
