#!/usr/bin/env node
import { randomBytes } from 'node:crypto';
import { mkdir, mkdtemp, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join, resolve } from 'node:path';
import { pathToFileURL } from 'node:url';

import { nonEmpty, positiveNumber, required } from './env.mjs';
import { FixtureCleanup } from './fixture-cleanup.mjs';
import { NativeVcsClient } from './native-vcs-client.mjs';
import { execute } from './subprocess.mjs';
import { assertSafeTarget, validateTargetKind } from './target-safety.mjs';
import { PRIVATE_RULE, runRedTeam } from './vcs-redteam-checks.mjs';

export { runRedTeam } from './vcs-redteam-checks.mjs';

const PUBLIC_VIEW = 'public';
const PUBLIC_REQUEST_ID = 'redteam-native-vcs';

if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) await main();

export function redTeamConfig(env = process.env) {
  const targetKind = nonEmpty('SCOPE_BENCH_TARGET_KIND', 'preview', env);
  validateTargetKind(targetKind);
  return {
    apiUrl: required('SCOPE_BENCH_API_URL', env).replace(/\/$/, ''),
    token: required('SCOPE_BENCH_AUTH_TOKEN', env),
    publicToken: env.SCOPE_BENCH_PUBLIC_TOKEN?.trim() || null,
    targetKind,
    timeoutMs: positiveNumber('SCOPE_BENCH_TIMEOUT_MS', 60_000, env),
    outputRoot: resolve(env.SCOPE_BENCH_OUTPUT_DIR || '.tmp/bench/vcs-security-redteam'),
  };
}

async function main() {
  const config = redTeamConfig();
  assertSafeTarget(config.apiUrl, config.targetKind);
  const cleanup = new FixtureCleanup((fixture) => api(config, repoPath(fixture), { method: 'DELETE' }));
  const report = { version: 1, generatedAt: new Date().toISOString(), apiUrl: config.apiUrl, repository: null, result: null, cleanup: null };
  try {
    const repository = await provisionRepository(config, cleanup);
    report.repository = { owner: repository.owner, repo: repository.repo, publicMember: Boolean(config.publicToken) };
    console.log(`red-team repository ${repository.owner}/${repository.repo} (${config.publicToken ? 'public-view member token' : 'owner token through the public view'})`);
    report.result = await runRedTeam({ ...redTeamClients(config, repository), log: (line) => console.log(`  ${line}`) });
  } catch (error) {
    report.result = { ok: false, error: error.message, checks: report.result?.checks || [] };
    console.error(`red-team run failed: ${error.message}`);
  } finally {
    report.cleanup = await cleanup.run();
    report.completedAt = new Date().toISOString();
    await mkdir(config.outputRoot, { recursive: true });
    const path = join(config.outputRoot, `${report.generatedAt.replaceAll(':', '-')}.json`);
    await writeFile(path, `${JSON.stringify(report, null, 2)}\n`);
    console.log(`results: ${path}`);
  }
  const failed = report.result.checks.filter(({ ok }) => !ok).length;
  console.log(`${report.result.checks.length - failed}/${report.result.checks.length} checks passed`);
  if (!report.result.ok || report.cleanup.failed.length) process.exitCode = 1;
}

export function redTeamClients(config, repository) {
  const base = { apiUrl: config.apiUrl, owner: repository.owner, repo: repository.repo, timeoutMs: config.timeoutMs };
  const owner = new NativeVcsClient({ ...base, token: config.token, view: repository.fullView });
  const publicCaller = new NativeVcsClient({ ...base, token: config.publicToken || config.token, view: PUBLIC_VIEW });
  return {
    owner,
    publicCaller,
    merger: config.publicToken ? publicCaller : owner,
    anonymous: new NativeVcsClient({ ...base, token: null, view: PUBLIC_VIEW }),
    publicApplyMode: config.publicToken ? 'main' : PUBLIC_REQUEST_ID,
  };
}

export function withPrivateRule(repoConfig) {
  const config = structuredClone(repoConfig);
  config.files.rules = [...(config.files.rules || []).filter((rule) => rule.path !== PRIVATE_RULE.path), { ...PRIVATE_RULE }];
  return config;
}

export function inviteToken(inviteUrl) {
  const token = new URL(inviteUrl).pathname.split('/').filter(Boolean).at(-1);
  if (!token) throw new Error(`invite URL has no token: ${inviteUrl}`);
  return token;
}

export async function provisionRepository(config, cleanup) {
  const created = await api(config, '/v1/repos', {
    method: 'POST', body: { name: `loadtest-vcs-redteam-${Date.now()}-${randomBytes(3).toString('hex')}`, file_default_zone: 'public' },
  });
  const repository = cleanup.repository({ owner: created.repo.owner_handle, repo: created.repo.name });
  const remotePath = new URL(created.init.git_remote_url).pathname;
  repository.fullView = remotePath.split('/')[2];
  const directory = cleanup.directory(await mkdtemp(join(tmpdir(), 'scope-vcs-redteam-')), 'fixture');
  for (const args of [['init', '-q'], ['symbolic-ref', 'HEAD', 'refs/heads/main'], ['config', 'user.email', 'redteam@scope.local'], ['config', 'user.name', 'Scope Red Team']]) {
    await git(args, directory);
  }
  await writeFile(join(directory, 'README.md'), 'Scope native VCS red-team fixture\n');
  await git(['add', '--all'], directory);
  await git(['commit', '-q', '-m', 'Seed red-team fixture'], directory);
  const head = (await git(['rev-parse', 'HEAD'], directory)).trim();
  const repoConfig = await api(config, `${repoPath(repository)}/config`);
  const intent = await api(config, `${repoPath(repository)}/push-intents`, {
    method: 'POST',
    body: { head_oid: head, base_config_hash: repoConfig.config_hash, config: withPrivateRule(repoConfig.config), view: repository.fullView },
  });
  const destination = new URL(remotePath, `${config.apiUrl}/`).toString();
  const pushToken = (created.init.token ?? created.init.push_token)?.secret ?? config.token;
  await git(['-c', 'push.recurseSubmodules=no', 'push', '-q', destination, `HEAD:${created.init.push_branch || 'main'}`], directory, {
    GIT_CONFIG_COUNT: '2',
    GIT_CONFIG_KEY_0: `http.${destination}.extraHeader`, GIT_CONFIG_VALUE_0: `Authorization: Bearer ${pushToken}`,
    GIT_CONFIG_KEY_1: `http.${destination}.extraHeader`, GIT_CONFIG_VALUE_1: `X-Scope-Push-Intent: ${intent.token}`,
  });
  const applied = await api(config, `${repoPath(repository)}/config`);
  if (!applied.config.files.rules.some((rule) => rule.path === PRIVATE_RULE.path && rule.zone === PRIVATE_RULE.zone)) {
    throw new Error('the private zone rule did not apply to the red-team repository');
  }
  if (config.publicToken) await invitePublicMember(config, repository);
  return repository;
}

async function invitePublicMember(config, repository) {
  const session = await api(config, '/v1/session', { token: config.publicToken });
  if (!session?.user?.email) throw new Error('SCOPE_BENCH_PUBLIC_TOKEN does not resolve to a signed-in user');
  const invite = await api(config, `${repoPath(repository)}/invites`, {
    method: 'POST',
    body: { email: session.user.email, permissions: { can_push: true, can_change_file_visibility: false, view: PUBLIC_VIEW } },
  });
  const link = await api(config, `${repoPath(repository)}/invites/${encodeURIComponent(invite.id)}/links`, { method: 'POST', body: {} });
  await api(config, `/v1/repository-invites/${encodeURIComponent(inviteToken(link.invite_url))}/accept`, {
    method: 'POST', body: {}, token: config.publicToken,
  });
}

async function git(args, cwd, env = undefined) {
  const result = await execute('git', args, { cwd, env, captureStdout: true, timeoutMs: 120_000 });
  if (result.code !== 0 || result.error || result.timedOut) {
    throw new Error(`git ${args.slice(0, 3).join(' ')} failed: ${result.error || result.stderr.slice(-500)}`);
  }
  return result.stdout;
}

async function api(config, path, options = {}) {
  const headers = { accept: 'application/json', authorization: `Bearer ${options.token || config.token}`, 'x-scope-cli-protocol': '5' };
  if (options.body) headers['content-type'] = 'application/json';
  const method = options.method || 'GET';
  const response = await fetch(`${config.apiUrl}${path}`, {
    method, headers, body: options.body ? JSON.stringify(options.body) : undefined, signal: AbortSignal.timeout(config.timeoutMs),
  });
  const body = await response.text();
  if (!response.ok) throw new Error(`${method} ${path}: HTTP ${response.status} ${body.slice(0, 300)}`);
  return body ? JSON.parse(body) : null;
}

function repoPath(fixture) {
  return `/v1/repos/${encodeURIComponent(fixture.owner)}/${encodeURIComponent(fixture.repo)}`;
}
